use glyph_core::RopeSlice;
use glyph_core::grapheme::{snap_to_grapheme_next, snap_to_grapheme_prev};
use glyph_core::position::line_content_len;
use glyph_editor::explorer::EditRow;
use glyph_editor::explorer::{EXPLORER_COLUMNS, EXPLORER_HINTS, EXPLORER_KEYS};
use glyph_editor::picker::{GAP, layout};
use glyph_editor::{
    Cell, CellChar, CellStyle, Column, Cut, DiffLine, Editor, Explorer, ExplorerMode, Item,
    Picker as Open, PreviewBody, PreviewPane, diff_line,
};
use glyph_render::{ColorSpan, Layer, Rect, Rgba, TextRun, TextSystem};

use crate::component::{Component, Frame, Over, Size, clipped, is_empty, push_clipped};
use crate::hit::{Hit, contains};
use crate::lines::{Lines, Shaped};

const PADDING: (f32, f32) = (8.0, 4.0);
const BAR_WIDTH: f32 = 2.0;
const PROMPT: &str = "> ";
const WIDTH_SHARE: f32 = 0.9;
const MAX_CELLS: f32 = 120.0;
const HEIGHT_SHARE: f32 = 0.7;
/// Box cells the preview needs beside the list.
const PREVIEW_MIN_CELLS: usize = 80;
/// The list's share of the box when the preview shows.
const LIST_SHARE: f32 = 0.45;
const MARK: &str = "● ";
const UNMARKED: &str = "  ";
const SEPARATOR: f32 = 1.0;
/// The fewest cells the preview's line numbers take.
const NUMBER_CELLS: usize = 3;
const FILTER: &str = "/ ";
const PATH_SEPARATOR: &str = " › ";

/// What the box shows: the open picker, or else the open explorer.
#[derive(Debug, Clone, Copy)]
enum Shown<'a> {
    Picker(&'a Open),
    Explorer(&'a Explorer),
}

impl<'a> Shown<'a> {
    fn of(editor: &'a Editor) -> Option<Self> {
        editor
            .picker()
            .map(Self::Picker)
            .or_else(|| editor.explorer().map(Self::Explorer))
    }

    /// The rows, a new one being named counted.
    fn len(self) -> usize {
        match self {
            Self::Picker(picker) => picker.len(),
            Self::Explorer(explorer) => {
                explorer.len() + usize::from(explorer.edit_row().is_some_and(|edit| edit.inserted))
            }
        }
    }

    fn scroll(self) -> usize {
        match self {
            Self::Picker(picker) => picker.scroll(),
            Self::Explorer(explorer) => explorer.scroll(),
        }
    }

    fn selected(self) -> Option<usize> {
        match self {
            Self::Picker(picker) => picker.selected(),
            Self::Explorer(explorer) if explorer.help() => None,
            Self::Explorer(explorer) => explorer
                .edit_row()
                .map(|edit| edit.row)
                .or_else(|| explorer.selected()),
        }
    }

    /// The rows under the top row before the list: the explorer's filter.
    fn offset(self) -> usize {
        match self {
            Self::Picker(_) => 0,
            Self::Explorer(explorer) => usize::from(explorer.filter().is_some()),
        }
    }

    /// Rows drawn in place of the list: the explorer's keys, an empty
    /// directory or why it cannot be read.
    fn notes(self) -> Option<Vec<(String, Option<String>)>> {
        let Self::Explorer(explorer) = self else {
            return None;
        };
        if explorer.help() {
            return Some(
                EXPLORER_KEYS
                    .iter()
                    .map(|(keys, does)| ((*keys).to_owned(), Some((*does).to_owned())))
                    .collect(),
            );
        }
        if explorer.edit_row().is_some() {
            return None;
        }
        if let Some(error) = explorer.error() {
            return Some(vec![(error.to_owned(), None)]);
        }
        explorer
            .is_empty_dir()
            .then(|| vec![("empty".to_owned(), None)])
    }

    /// The rows the list shows from its scroll on, at most `rows`.
    fn shown_rows(self, rows: usize) -> usize {
        let rows = rows.saturating_sub(self.offset());
        match self.notes() {
            Some(notes) => notes.len().min(rows),
            None => self.len().saturating_sub(self.scroll()).min(rows),
        }
    }
}

/// Where the parts of the picker box go in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Geometry {
    frame_box: Rect,
    /// The list rows' area, under the input row.
    list: Rect,
    /// The preview pane, its title row first, when it shows.
    preview: Option<Rect>,
    /// The hint row, when shown.
    hints: Option<Rect>,
    rows: usize,
    /// Cells a list row has room for.
    room: usize,
}

/// The open picker in a box centered over the panes: the query after
/// `> ` with a bar caret and `<matched>/<total>` on the right (`<n>
/// marked · ` before it while rows are marked), `…` after it while the
/// list may still change, then the rows, the selected one on the
/// selection color. Rows are cells in the kind's columns, a gap between
/// them, cut with `…` on the column's side; matched chars in
/// `picker-match`, other cells in their style's color. In a kind with
/// marks every row starts with two cells, `●` in `picker-match` when
/// marked. With the preview on and room for it (80 cells of box) the list
/// takes the left 45 % and the selected row's preview the right of a
/// separator: a title row, then line numbers and text with its colors,
/// the row's line on the current line color and its range on the search
/// hit color. The hint row lists the kind's keys at the bottom.
#[derive(Debug, Default, Clone, Copy)]
pub struct Picker;

impl Picker {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// The box inside the fill area.
    fn frame_box(area: Rect, frame: &Frame<'_>) -> Rect {
        let width = (area.width * WIDTH_SHARE).min(MAX_CELLS * frame.cell_width);
        let height = area.height * HEIGHT_SHARE;
        Rect::new(
            area.x + (area.width - width) / 2.0,
            area.y + (area.height - height) / 2.0,
            width,
            height,
        )
    }

    /// Whole rows that fit under the input row, the hint row left out.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn rows(frame_box: Rect, line_height: f32, hints: bool) -> usize {
        if line_height <= 0.0 {
            return 0;
        }
        let rows = ((frame_box.height - 2.0 * PADDING.1 - line_height) / line_height)
            .floor()
            .max(0.0) as usize;
        rows.saturating_sub(usize::from(hints && rows > 1))
    }

    /// The cells `width` has room for inside the padding.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn cells(width: f32, frame: &Frame<'_>) -> usize {
        if frame.cell_width > 0.0 {
            ((width - 2.0 * PADDING.0) / frame.cell_width)
                .floor()
                .max(1.0) as usize
        } else {
            usize::MAX
        }
    }

    /// The parts of the box; the preview shows when `preview` and the box
    /// is wide enough.
    #[allow(clippy::cast_precision_loss)]
    fn geometry(area: Rect, frame: &Frame<'_>, preview: bool) -> Geometry {
        Self::geometry_with(area, frame, preview, frame.options.picker_hints)
    }

    /// As `geometry`, with the hint row shown when `hints`.
    #[allow(clippy::cast_precision_loss)]
    fn geometry_with(area: Rect, frame: &Frame<'_>, preview: bool, hints: bool) -> Geometry {
        let frame_box = Self::frame_box(area, frame);
        let rows = Self::rows(frame_box, frame.line_height, hints);
        let top = frame_box.y + PADDING.1 + frame.line_height;
        let height = rows as f32 * frame.line_height;
        let wide = Self::cells(frame_box.width, frame) >= PREVIEW_MIN_CELLS;
        let (list_width, preview) = if preview && wide && frame.cell_width > 0.0 {
            let inner = Self::cells(frame_box.width, frame);
            let list_cells = (inner as f32 * LIST_SHARE).floor();
            let list_width = list_cells * frame.cell_width + 2.0 * PADDING.0;
            let x = frame_box.x + list_width + frame.cell_width;
            let rect = Rect::new(x, top, (frame_box.x + frame_box.width - x).max(0.0), height);
            (list_width, Some(rect))
        } else {
            (frame_box.width, None)
        };
        let hints = (hints && rows > 0).then(|| {
            Rect::new(
                frame_box.x,
                top + height,
                frame_box.width,
                frame.line_height,
            )
        });
        Geometry {
            frame_box,
            list: Rect::new(frame_box.x, top, list_width, height),
            preview,
            hints,
            rows,
            room: Self::cells(list_width, frame),
        }
    }

    /// The explorer's directory as segments split by ` › `, its last one
    /// in the text color and the rest dimmed, cut from the left with `…`
    /// to `cells`.
    fn path_bar(label: &str, cells: usize, frame: &Frame<'_>) -> (String, Vec<ColorSpan>) {
        let mut segments: Vec<&str> = label.split('/').filter(|part| !part.is_empty()).collect();
        if label.starts_with('/') {
            segments.insert(0, "/");
        }
        let last = segments.pop().unwrap_or("/");
        let mut head = segments.join(PATH_SEPARATOR);
        if !head.is_empty() {
            head.push_str(PATH_SEPARATOR);
        }
        let room = cells.saturating_sub(last.chars().count());
        let (head, _) = cut_left(&head, room);
        let shown = format!("{head}{last}");
        let spans = vec![
            ColorSpan {
                bytes: 0..head.len(),
                color: frame.theme.status_foreground,
            },
            ColorSpan {
                bytes: head.len()..shown.len(),
                color: frame.theme.foreground,
            },
        ];
        (shown, spans)
    }

    fn geometry_for(editor: &Editor, area: Rect, frame: &Frame<'_>) -> Geometry {
        let hints = frame.options.picker_hints || editor.file_question().is_some();
        Self::geometry_with(area, frame, editor.picker_shows_preview(), hints)
    }

    /// The query's caret bar, before clipping.
    fn caret_rect(
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        let frame_box = Self::frame_box(area, frame);
        let (line, chars, row) = match Shown::of(editor)? {
            Shown::Picker(picker) => (0, PROMPT.chars().count() + picker.cursor(), 0.0),
            Shown::Explorer(explorer) if explorer.mode() == ExplorerMode::Filter => (
                2,
                FILTER.chars().count() + explorer.filter_cursor(),
                frame.line_height,
            ),
            Shown::Explorer(explorer) if explorer.mode() == ExplorerMode::Edit => {
                let edit = explorer.edit_row()?;
                let shown = edit.row.checked_sub(explorer.scroll())?;
                let geometry = Self::geometry_for(editor, area, frame);
                let offset = usize::from(explorer.filter().is_some());
                let line = 2 + offset + shown;
                let x = shaped
                    .get(line)?
                    .carets()
                    .x(edit_prefix(explorer, geometry.room) + edit.cursor);
                #[allow(clippy::cast_precision_loss)]
                let y = geometry.list.y + (offset + shown) as f32 * frame.line_height;
                return Some(Rect::new(
                    frame_box.x + PADDING.0 + x,
                    y,
                    BAR_WIDTH,
                    frame.line_height,
                ));
            }
            Shown::Explorer(_) => return None,
        };
        let x = shaped.get(line)?.carets().x(chars);
        Some(Rect::new(
            frame_box.x + PADDING.0 + x,
            frame_box.y + PADDING.1 + row,
            BAR_WIDTH,
            frame.line_height,
        ))
    }

    fn count(editor: &Editor, shown: Shown<'_>) -> String {
        match shown {
            Shown::Picker(picker) => {
                let stale = if picker.is_stale() { "…" } else { "" };
                let marked = match picker.marked_count() {
                    0 => String::new(),
                    n => format!("{n} marked · "),
                };
                format!(
                    "{marked}{}/{}{stale}",
                    picker.matched(),
                    picker.items().len()
                )
            }
            Shown::Explorer(explorer) => {
                let stale = if explorer.is_stale() { "…" } else { "" };
                let deep = if explorer.deep() { "deep · " } else { "" };
                let taken = match editor.explorer_taken() {
                    Some((n, true)) => format!("{n} to copy · "),
                    Some((n, false)) => format!("{n} to move · "),
                    None => String::new(),
                };
                let marked = match explorer.marked_count() {
                    0 => String::new(),
                    n => format!("{n} marked · "),
                };
                format!(
                    "{taken}{marked}{deep}{}/{}{stale}",
                    explorer.matched(),
                    explorer.items().len()
                )
            }
        }
    }

    /// The preview's lines: the title, then the body's.
    fn preview_lines(
        pane: &PreviewPane<'_>,
        rows: usize,
        cells: usize,
        frame: &Frame<'_>,
        lines: &mut Lines,
        index: &mut usize,
    ) {
        lines.push(*index, &pane.title);
        *index += 1;
        let body = rows.saturating_sub(1);
        match &pane.body {
            PreviewBody::Text {
                text,
                top,
                line,
                diff,
                ..
            } => {
                let text_slice = text.slice(..);
                let end = top.saturating_add(body).min(text_slice.len_lines());
                let numbers = number_cells(end);
                if *diff {
                    for n in *top..end {
                        let start = text_slice.line_to_char(n);
                        let len = line_content_len(text_slice, n)
                            .unwrap_or_default()
                            .min(cells);
                        let slice = text_slice.slice(start..start + len);
                        let color = match diff_line(text, *line, n) {
                            DiffLine::Added => Some(frame.theme.diff_added),
                            DiffLine::Deleted => Some(frame.theme.diff_deleted),
                            DiffLine::Meta => Some(frame.theme.status_foreground),
                            DiffLine::Context => None,
                        };
                        let colors = color.map(|color| ColorSpan {
                            bytes: 0..slice.len_bytes(),
                            color,
                        });
                        lines.push_colored(*index, slice, colors);
                        *index += 1;
                    }
                    return;
                }
                let spans = pane.body.highlights(*top..end);
                let mut next = 0;
                for n in *top..end {
                    let start = text_slice.line_to_char(n);
                    let len = line_content_len(text_slice, n)
                        .unwrap_or_default()
                        .min(cells);
                    let slice = text_slice.slice(start..start + len);
                    let from = text_slice.char_to_byte(start);
                    let to = from + slice.len_bytes();
                    let number = format!("{:>numbers$} ", n + 1);
                    let shift = number.len();
                    let mut shown = number;
                    for chunk in slice.chunks() {
                        shown.push_str(chunk);
                    }
                    let mut colors = vec![ColorSpan {
                        bytes: 0..shift - 1,
                        color: if n == *line {
                            frame.theme.line_number_current
                        } else {
                            frame.theme.line_number
                        },
                    }];
                    while spans.get(next).is_some_and(|span| span.bytes.end <= from) {
                        next += 1;
                    }
                    colors.extend(
                        spans[next..]
                            .iter()
                            .take_while(|span| span.bytes.start < to)
                            .filter_map(|span| {
                                let color = frame.theme.syntax_color(span.highlight.name())?;
                                let bytes = span.bytes.start.max(from) - from + shift
                                    ..span.bytes.end.min(to) - from + shift;
                                (!bytes.is_empty()).then_some(ColorSpan { bytes, color })
                            }),
                    );
                    lines.push_colored(*index, RopeSlice::from(shown.as_str()), colors);
                    *index += 1;
                }
            }
            PreviewBody::Plain(text) => {
                for line in text.lines().take(body) {
                    let (shown, _) = cut_right(line, cells);
                    lines.push(*index, &shown);
                    *index += 1;
                }
            }
            PreviewBody::Message(message) => {
                lines.push(*index, message);
                *index += 1;
            }
            PreviewBody::Loading => {}
        }
    }
}

/// The cells of the preview's line numbers up to `end`.
fn number_cells(end: usize) -> usize {
    (end.max(1).ilog10() as usize + 1).max(NUMBER_CELLS)
}

impl Component for Picker {
    fn size(&self, _editor: &Editor, _frame: &Frame<'_>) -> Size {
        Size::Overlay(Over::Workspace)
    }

    fn hit(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        _text: &TextSystem,
        point: (f32, f32),
    ) -> Option<Hit> {
        let shown = Shown::of(editor)?;
        let geometry = Self::geometry_for(editor, area, frame);
        if !contains(geometry.frame_box, point) {
            return None;
        }
        if geometry.preview.is_some_and(|rect| contains(rect, point)) {
            return Some(Hit::PickerPreview);
        }
        let row = contains(geometry.list, point)
            .then(|| row_at(geometry.list, frame.line_height, point.1))
            .flatten()
            .and_then(|row| row.checked_sub(shown.offset()))
            .filter(|&row| shown.notes().is_none() && shown.scroll() + row < shown.len());
        Some(match shown {
            Shown::Picker(_) => Hit::Picker { row },
            Shown::Explorer(_) => Hit::Explorer { row },
        })
    }

    fn picker_rows(&self, area: Rect, frame: &Frame<'_>) -> Option<(usize, Option<usize>)> {
        let geometry = Self::geometry(area, frame, true);
        Some((
            geometry.rows,
            geometry.preview.map(|_| geometry.rows.saturating_sub(1)),
        ))
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        let Some(shown) = Shown::of(editor) else {
            return;
        };
        let geometry = Self::geometry_for(editor, area, frame);
        if is_empty(geometry.frame_box) {
            return;
        }
        let count = Self::count(editor, shown);
        match shown {
            Shown::Picker(picker) => lines.push(0, &format!("{PROMPT}{}", picker.query())),
            Shown::Explorer(_) => {
                let label = editor.explorer_label().unwrap_or_default();
                let room = Picker::cells(geometry.frame_box.width, frame)
                    .saturating_sub(count.chars().count() + 2);
                let (bar, spans) = Self::path_bar(&label, room, frame);
                lines.push_colored(0, RopeSlice::from(bar.as_str()), spans);
            }
        }
        lines.push(1, &count);
        if let Shown::Explorer(explorer) = shown
            && let Some(filter) = explorer.filter()
        {
            lines.push(2, &format!("{FILTER}{filter}"));
        }
        list_lines(
            shown,
            shown.shown_rows(geometry.rows),
            geometry.room,
            frame,
            lines,
        );
        let mut index = 0;
        if geometry.hints.is_some() {
            let hints = match shown {
                Shown::Picker(picker) => picker.kind().hints(),
                Shown::Explorer(explorer) => explorer
                    .question()
                    .map_or_else(|| EXPLORER_HINTS.to_owned(), str::to_owned),
            };
            let room = Picker::cells(geometry.frame_box.width, frame);
            lines.push(index, &cut_right(&hints, room).0);
            index += 1;
        }
        if let (Some(rect), Some(pane)) = (geometry.preview, editor.picker_preview()) {
            let cells = Picker::cells(rect.width + 2.0 * PADDING.0, frame);
            Self::preview_lines(&pane, geometry.rows, cells, frame, lines, &mut index);
        }
    }

    #[allow(clippy::cast_precision_loss, clippy::too_many_lines)]
    fn render(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    ) {
        let Some(picker) = Shown::of(editor) else {
            return;
        };
        let geometry = Self::geometry_for(editor, area, frame);
        let frame_box = geometry.frame_box;
        let offset = picker.offset();
        if is_empty(frame_box) || shaped.len() < 2 + offset {
            return;
        }
        push_clipped(
            &mut layer.under,
            frame_box,
            frame.theme.picker_background,
            frame_box,
        );
        let first = shaped.lines().start;
        let y = frame_box.y + PADDING.1;
        let count_width = shaped.get(1).map_or(0.0, |line| line.width());
        let count_x = frame_box.x + frame_box.width - PADDING.0 - count_width;
        let input_clip = Rect::new(
            frame_box.x,
            frame_box.y,
            (count_x - PADDING.0 - frame_box.x).max(0.0),
            frame_box.height,
        );
        layer.text.push(TextRun {
            lines: first..first + 1,
            origin: (frame_box.x + PADDING.0, y),
            clip: input_clip,
            color: frame.theme.foreground,
        });
        layer.text.push(TextRun {
            lines: first + 1..first + 2,
            origin: (count_x, y),
            clip: frame_box,
            color: frame.theme.status_foreground,
        });
        if offset > 0 {
            layer.text.push(TextRun {
                lines: first + 2..first + 3,
                origin: (frame_box.x + PADDING.0, geometry.list.y),
                clip: frame_box,
                color: frame.theme.foreground,
            });
        }
        let first = first + offset;
        let list_y = geometry.list.y + offset as f32 * frame.line_height;
        let list_clip = clipped(geometry.list, frame_box).unwrap_or(geometry.list);
        let shown = picker
            .shown_rows(geometry.rows)
            .min(shaped.len() - 2 - offset);
        if let Some(selected) = picker.selected()
            && let Some(n) = selected.checked_sub(picker.scroll())
            && n < shown
        {
            let rect = Rect::new(
                frame_box.x,
                list_y + n as f32 * frame.line_height,
                geometry.list.width,
                frame.line_height,
            );
            push_clipped(&mut layer.under, rect, frame.theme.selection, frame_box);
        }
        if shown > 0 {
            layer.text.push(TextRun {
                lines: first + 2..first + 2 + shown,
                origin: (frame_box.x + PADDING.0, list_y),
                clip: list_clip,
                color: frame.theme.foreground,
            });
        }
        let mut next = first + 2 + shown;
        if let Some(rect) = geometry.hints
            && next < shaped.lines().end
        {
            layer.text.push(TextRun {
                lines: next..next + 1,
                origin: (frame_box.x + PADDING.0, rect.y),
                clip: frame_box,
                color: frame.theme.status_foreground,
            });
            next += 1;
        }
        if let (Some(rect), Some(pane)) = (geometry.preview, editor.picker_preview()) {
            let separator = Rect::new(
                rect.x - frame.cell_width / 2.0 - SEPARATOR / 2.0,
                rect.y,
                SEPARATOR,
                rect.height,
            );
            push_clipped(
                &mut layer.under,
                separator,
                frame.theme.separator,
                frame_box,
            );
            let clip = clipped(rect, frame_box).unwrap_or(rect);
            let origin = (rect.x + PADDING.0, rect.y);
            let end = shaped.lines().end;
            if next < end {
                layer.text.push(TextRun {
                    lines: next..next + 1,
                    origin,
                    clip,
                    color: frame.theme.status_foreground,
                });
            }
            let body = (next + 1).min(end)..end;
            let body_y = rect.y + frame.line_height;
            if let PreviewBody::Text {
                text,
                top,
                line,
                range,
                diff: false,
                ..
            } = &pane.body
            {
                let numbers = number_cells(top.saturating_add(body.len()));
                let shift = numbers + 1;
                if let Some(n) = line.checked_sub(*top)
                    && n < body.len()
                {
                    let row = Rect::new(
                        rect.x,
                        body_y + n as f32 * frame.line_height,
                        rect.width,
                        frame.line_height,
                    );
                    push_clipped(&mut layer.under, row, frame.theme.current_line, clip);
                }
                if let Some(range) = range {
                    let text = text.slice(..);
                    for (k, n) in (*top..top + body.len()).enumerate() {
                        let start = text.line_to_char(n);
                        let len = line_content_len(text, n).unwrap_or_default();
                        let from = range.start.max(start);
                        let to = range.end.min(start + len + 1);
                        if from >= to {
                            continue;
                        }
                        let Some(shaped_line) = shaped.get(body.start - shaped.lines().start + k)
                        else {
                            continue;
                        };
                        let carets = shaped_line.carets();
                        let x0 = carets.x(shift + from - start);
                        let x1 = if to > start + len {
                            carets.x(shift + len) + frame.cell_width
                        } else {
                            carets.x(shift + to - start)
                        };
                        let hit = Rect::new(
                            origin.0 + x0,
                            body_y + k as f32 * frame.line_height,
                            (x1 - x0).max(0.0),
                            frame.line_height,
                        );
                        push_clipped(&mut layer.under, hit, frame.theme.search_hit, clip);
                    }
                }
            }
            if !body.is_empty() {
                let color = match pane.body {
                    PreviewBody::Message(_) => frame.theme.status_foreground,
                    PreviewBody::Text { .. } | PreviewBody::Plain(_) | PreviewBody::Loading => {
                        frame.theme.foreground
                    }
                };
                layer.text.push(TextRun {
                    lines: body,
                    origin: (origin.0, body_y),
                    clip,
                    color,
                });
            }
        }
        if frame.cursor_visible
            && let Some(bar) = Self::caret_rect(editor, area, frame, shaped)
        {
            push_clipped(&mut layer.over, bar, frame.theme.cursor, input_clip);
        }
    }

    fn caret(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        let frame_box = Self::frame_box(area, frame);
        if is_empty(frame_box) {
            return None;
        }
        clipped(Self::caret_rect(editor, area, frame, shaped)?, frame_box)
    }
}

/// The list's lines: the notes, or else the rows from the scroll on.
fn list_lines(shown: Shown<'_>, rows: usize, room: usize, frame: &Frame<'_>, lines: &mut Lines) {
    if let Some(notes) = shown.notes() {
        for (n, (first, second)) in notes.into_iter().take(rows).enumerate() {
            let (text, color) = match &second {
                Some(second) => (format!("{first:<34}{second}"), frame.theme.picker_match),
                None => (first.clone(), frame.theme.status_foreground),
            };
            let spans = vec![ColorSpan {
                bytes: 0..first.len(),
                color,
            }];
            lines.push_colored(n, RopeSlice::from(text.as_str()), spans);
        }
    } else {
        let (columns, widths, marks) = match shown {
            Shown::Picker(picker) => (
                picker.kind().columns(),
                picker.widths(),
                picker.kind().marks(),
            ),
            Shown::Explorer(explorer) => (&EXPLORER_COLUMNS[..], explorer.widths(), true),
        };
        let room = room.saturating_sub(if marks { MARK.chars().count() } else { 0 });
        let widths = layout(columns, widths, room);
        for d in shown.scroll()..shown.scroll() + rows {
            let edit = match shown {
                Shown::Explorer(explorer) => explorer.edit_row(),
                Shown::Picker(_) => None,
            };
            let n = match edit {
                Some(edit) if edit.row == d => {
                    let Shown::Explorer(explorer) = shown else {
                        continue;
                    };
                    let (text, spans) = edit_text(explorer, &edit, &widths, frame);
                    lines.push_colored(d, RopeSlice::from(text.as_str()), spans);
                    continue;
                }
                Some(edit) if edit.inserted && d > edit.row => d - 1,
                _ => d,
            };
            let (row, marked) = match shown {
                Shown::Picker(picker) => (
                    picker.row(n),
                    picker.item_of(n).is_some_and(|item| picker.is_marked(item)),
                ),
                Shown::Explorer(explorer) => (
                    explorer.row(n),
                    explorer
                        .item_of(n)
                        .is_some_and(|item| explorer.is_marked(item)),
                ),
            };
            let Some((item, indices)) = row else {
                continue;
            };
            let (text, spans) = row_text(item, indices, &widths, columns, marks, marked, frame);
            lines.push_colored(d, RopeSlice::from(text.as_str()), spans);
        }
    }
}

/// The chars before the name in an edited row: the mark cells, the icon
/// column and the gap.
fn edit_prefix(explorer: &Explorer, room: usize) -> usize {
    let room = room.saturating_sub(MARK.chars().count());
    let widths = layout(&EXPLORER_COLUMNS, explorer.widths(), room);
    let icon = widths.first().copied().unwrap_or(0).max(1);
    MARK.chars().count() + icon + GAP.chars().count()
}

/// A row whose name is typed: `+` for a new entry or the entry's icon,
/// then the name; all of it in `explorer-error` while the name cannot be
/// used.
fn edit_text(
    explorer: &Explorer,
    edit: &EditRow<'_>,
    widths: &[usize],
    frame: &Frame<'_>,
) -> (String, Vec<ColorSpan>) {
    let icon_width = widths.first().copied().unwrap_or(0).max(1);
    let icon = if edit.inserted {
        "+".to_owned()
    } else {
        explorer
            .row(edit.row)
            .and_then(|(item, _)| item.cells.first())
            .map_or_else(String::new, |cell| cell.text.to_string())
    };
    let mut text = UNMARKED.to_owned();
    let icon_start = text.len();
    text.push_str(&icon);
    let icon_end = text.len();
    let pad = icon_width.saturating_sub(icon.chars().count());
    text.extend(std::iter::repeat_n(' ', pad));
    text.push_str(GAP);
    let name_start = text.len();
    text.push_str(edit.text);
    let mut spans = Vec::new();
    if edit.error.is_some() {
        spans.push(ColorSpan {
            bytes: icon_start..text.len(),
            color: frame.theme.explorer_error,
        });
    } else {
        let icon_color = if edit.inserted {
            frame.theme.status_foreground
        } else {
            frame.theme.explorer_dir
        };
        spans.push(ColorSpan {
            bytes: icon_start..icon_end,
            color: icon_color,
        });
        if name_start < text.len() {
            spans.push(ColorSpan {
                bytes: name_start..text.len(),
                color: frame.theme.foreground,
            });
        }
    }
    (text, spans)
}

/// The list row under `y`, from the top of the rows shown.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn row_at(list: Rect, line_height: f32, y: f32) -> Option<usize> {
    if line_height <= 0.0 || y < list.y {
        return None;
    }
    Some(((y - list.y) / line_height).floor() as usize)
}

const fn style_color(style: CellStyle, frame: &Frame<'_>) -> Option<Rgba> {
    match style {
        CellStyle::Normal => None,
        CellStyle::Dim => Some(frame.theme.status_foreground),
        CellStyle::Modified | CellStyle::Warning => Some(frame.theme.warning),
        CellStyle::Error => Some(frame.theme.error),
        CellStyle::Info => Some(frame.theme.info),
        CellStyle::Hint => Some(frame.theme.hint),
        CellStyle::Mark => Some(frame.theme.mark),
        CellStyle::Dir => Some(frame.theme.explorer_dir),
        CellStyle::Added => Some(frame.theme.diff_added),
        CellStyle::Changed => Some(frame.theme.diff_changed),
        CellStyle::Deleted => Some(frame.theme.diff_deleted),
    }
}

/// A row as drawn: the mark cells, then each shown column's cell cut and
/// padded to its width with the gap between, trailing spaces cut; one
/// color per char, matched chars in `picker-match`.
fn row_text(
    item: &Item,
    indices: &[CellChar],
    widths: &[usize],
    columns: &[Column],
    marks: bool,
    marked: bool,
    frame: &Frame<'_>,
) -> (String, Vec<ColorSpan>) {
    let mut shown = String::new();
    let mut colors: Vec<(usize, usize, Rgba)> = Vec::new();
    if marks {
        let start = shown.len();
        shown.push_str(if marked { MARK } else { UNMARKED });
        if marked {
            colors.push((
                start,
                start + MARK.trim_end().len(),
                frame.theme.picker_match,
            ));
        }
    }
    let last = widths.iter().rposition(|&width| width > 0);
    let mut first = true;
    for (n, (&width, column)) in widths.iter().zip(columns).enumerate() {
        if width == 0 {
            continue;
        }
        if !first {
            shown.push_str(GAP);
        }
        first = false;
        let empty = Cell::styled("", CellStyle::Normal);
        let cell = item.cells.get(n).unwrap_or(&empty);
        let (text, offset) = match column.cut {
            Cut::Left => cut_left(&cell.text, width),
            Cut::Right => {
                let (text, _) = cut_right(&cell.text, width);
                (text, 0)
            }
        };
        let style = style_color(cell.style, frame);
        let matched: Vec<usize> = indices
            .iter()
            .filter(|at| at.cell == n)
            .filter_map(|at| (at.index + 1).checked_sub(offset))
            .collect();
        let kept = text.chars().count();
        for (k, (byte, c)) in text.char_indices().enumerate() {
            let bytes = shown.len() + byte..shown.len() + byte + c.len_utf8();
            let color = if c != '…' && matched.contains(&(k + 1)) {
                Some(frame.theme.picker_match)
            } else {
                style
            };
            if let Some(color) = color {
                match colors.last_mut() {
                    Some((_, end, last)) if *end == bytes.start && *last == color => {
                        *end = bytes.end;
                    }
                    _ => colors.push((bytes.start, bytes.end, color)),
                }
            }
        }
        shown.push_str(&text);
        if Some(n) != last {
            shown.extend(std::iter::repeat_n(' ', width.saturating_sub(kept)));
        }
    }
    shown.truncate(shown.trim_end().len());
    let len = shown.len();
    let spans = colors
        .into_iter()
        .filter(|(start, _, _)| *start < len)
        .map(|(start, end, color)| ColorSpan {
            bytes: start..end.min(len),
            color,
        })
        .collect();
    (shown, spans)
}

/// `text` in at most `cells` chars, cut at the left after a `…`, and how
/// many chars of `text` the shown chars start after, the `…` counted as
/// one of them.
fn cut_left(text: &str, cells: usize) -> (String, usize) {
    let len = text.chars().count();
    if len <= cells {
        return (text.to_owned(), 0);
    }
    if cells == 0 {
        return (String::new(), len);
    }
    let cut = snap_to_grapheme_next(RopeSlice::from(text), len - (cells - 1));
    let rest: String = text.chars().skip(cut).collect();
    (format!("…{rest}"), cut - 1)
}

/// `text` in at most `cells` chars, cut at the right with `…`, and how
/// many of its chars are kept.
pub(crate) fn cut_right(text: &str, cells: usize) -> (String, usize) {
    let len = text.chars().count();
    if len <= cells {
        return (text.to_owned(), len);
    }
    if cells == 0 {
        return (String::new(), 0);
    }
    let kept = snap_to_grapheme_prev(RopeSlice::from(text), cells - 1);
    let mut shown: String = text.chars().take(kept).collect();
    shown.push('…');
    (shown, kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_fit_under_the_input_row_and_over_the_hints() {
        let frame_box = |height| Rect::new(0.0, 0.0, 100.0, height);
        assert_eq!(Picker::rows(frame_box(0.0), 20.0, false), 0);
        assert_eq!(Picker::rows(frame_box(47.9), 20.0, false), 0);
        assert_eq!(Picker::rows(frame_box(48.0), 20.0, false), 1);
        assert_eq!(Picker::rows(frame_box(48.0), 20.0, true), 1);
        assert_eq!(Picker::rows(frame_box(68.0), 20.0, false), 2);
        assert_eq!(Picker::rows(frame_box(68.0), 20.0, true), 1);
        assert_eq!(Picker::rows(frame_box(68.0), 0.0, false), 0);
    }

    #[test]
    fn cells_are_cut_at_the_right() {
        assert_eq!(cut_right("abc", 3), ("abc".to_owned(), 3));
        assert_eq!(cut_right("abcd", 3), ("ab…".to_owned(), 2));
        assert_eq!(cut_right("abcd", 1), ("…".to_owned(), 0));
        assert_eq!(cut_right("abcd", 0), (String::new(), 0));
        assert_eq!(cut_right("ae\u{301}x", 3), ("a…".to_owned(), 1));
    }

    #[test]
    fn cells_are_cut_at_the_left() {
        assert_eq!(cut_left("abc", 3), ("abc".to_owned(), 0));
        assert_eq!(cut_left("abcdef", 4), ("…def".to_owned(), 2));
        assert_eq!(cut_left("abcd", 0), (String::new(), 4));
        assert_eq!(cut_left("abe\u{301}x", 3), ("…x".to_owned(), 3));
    }

    #[test]
    fn rows_under_a_point() {
        let list = Rect::new(0.0, 10.0, 100.0, 60.0);
        assert_eq!(row_at(list, 20.0, 5.0), None);
        assert_eq!(row_at(list, 20.0, 10.0), Some(0));
        assert_eq!(row_at(list, 20.0, 49.9), Some(1));
        assert_eq!(row_at(list, 0.0, 30.0), None);
        assert_eq!(number_cells(9), 3);
        assert_eq!(number_cells(12_345), 5);
    }
}
