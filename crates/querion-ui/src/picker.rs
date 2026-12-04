use std::borrow::Cow;
use std::ops::Range;

use querion_core::RopeSlice;
use querion_core::grapheme::{snap_to_grapheme_next, snap_to_grapheme_prev};
use querion_core::position::line_content_len;
use querion_editor::explorer::EditRow;
use querion_editor::explorer::{EXPLORER_COLUMNS, EXPLORER_HINTS, EXPLORER_KEYS};
use querion_editor::picker::{Align, GAP, layout, unknown_column};
use querion_editor::symbols::kind_capture;
use querion_editor::{
    Cell, CellChar, CellStyle, ChangeGroup, Column, Cut, DiffLine, Editor, Explorer, ExplorerMode,
    Guide, Item, Picker as Open, PreviewBody, PreviewPane, diff_line,
};
use querion_render::{ColorSpan, Face, Layer, Rect, Rgba, TextRun, TextSystem};

use crate::code_block::CORNER;
use crate::component::{Component, Frame, Over, Size, clipped, is_empty, push_clipped};
use crate::graph::faded;
use crate::guides::{Cells, Pen};
use crate::hit::{Hit, contains};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};
use crate::rounded::{Corners, RoundedBox, inset};
use crate::spinner;

const PADDING: (f32, f32) = (8.0, 4.0);
const BAR_WIDTH: f32 = 2.0;
const PROMPT: &str = "> ";
const WIDTH_SHARE: f32 = 0.8;
const HEIGHT_SHARE: f32 = 0.8;
const BORDER: f32 = 1.0;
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
const LOADING: &str = "loading…";
const PATH_SEPARATOR: &str = " › ";
/// A strike line's thickness and its height in the row, from the top.
const STRIKE: f32 = 1.0;
const STRIKE_AT: f32 = 0.55;
/// The alpha of a context row's guides.
const CONTEXT_GUIDE: f32 = 0.5;
/// A group header's band: its corner radius and how far it sits in from
/// each side of its row.
const BAND_RADIUS: f32 = 4.0;
const BAND_INSET: f32 = 1.0;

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
    /// directory or why it cannot be read, and that no rows came yet
    /// with `loading`.
    fn notes(self, loading: bool) -> Option<Vec<(String, Option<String>)>> {
        let loading = (loading && self.len() == 0).then(|| vec![(LOADING.to_owned(), None)]);
        let Self::Explorer(explorer) = self else {
            return loading;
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
            .or(loading)
    }

    /// The rows the list shows from its scroll on, at most `rows`.
    fn shown_rows(self, rows: usize, loading: bool) -> usize {
        let rows = rows.saturating_sub(self.offset());
        match self.notes(loading) {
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
/// marked · ` before it while rows are marked), a spinner after it while
/// the list keeps changing for a moment, then the rows, the selected one on the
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

    /// The box centered in the fill area.
    fn frame_box(area: Rect) -> Rect {
        let width = area.width * WIDTH_SHARE;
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
        let frame_box = Self::frame_box(area);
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
                face: Face::Regular,
            },
            ColorSpan {
                bytes: head.len()..shown.len(),
                color: frame.theme.foreground,
                face: Face::Regular,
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
        let frame_box = Self::frame_box(area);
        let (line, chars, row) = match Shown::of(editor)? {
            Shown::Picker(picker) => (0, input_row(picker, frame).2 + picker.cursor(), 0.0),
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
                let x = shaped.get(line)?.carets().x(edit_prefix(
                    explorer,
                    geometry.room,
                    frame.options.icons,
                ) + edit.cursor);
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
                let marked = match picker.marked_count() {
                    0 => String::new(),
                    n => format!("{n} marked · "),
                };
                let outline = picker.outline();
                let unknown = outline
                    .and_then(|outline| outline.unknown_kind())
                    .map_or_else(String::new, |tag| format!("no kind {tag} · "));
                let source = outline
                    .and_then(querion_editor::symbols::Outline::source)
                    .map_or_else(String::new, |source| format!(" · {}", source.name()));
                let ranked = outline.is_none() && !picker.kind().is_live();
                let column = ranked
                    .then(|| unknown_column(picker.query(), picker.kind().columns()))
                    .flatten()
                    .map_or_else(String::new, |message| format!("{message} · "));
                let count = picker.note().map_or_else(
                    || format!("{}/{}", picker.matched(), picker.total()),
                    str::to_owned,
                );
                format!("{unknown}{column}{marked}{count}{source}")
            }
            Shown::Explorer(explorer) => {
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
                    "{taken}{marked}{deep}{}/{}",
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
                            face: Face::Regular,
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
                        face: Face::Regular,
                    }];
                    while spans.get(next).is_some_and(|span| span.bytes.end <= from) {
                        next += 1;
                    }
                    colors.extend(
                        spans[next..]
                            .iter()
                            .take_while(|span| span.bytes.start < to)
                            .filter_map(|span| {
                                let bytes = span.bytes.start.max(from) - from + shift
                                    ..span.bytes.end.min(to) - from + shift;
                                if bytes.is_empty() {
                                    return None;
                                }
                                frame.theme.syntax_span(
                                    span.highlight.name(),
                                    bytes,
                                    frame.theme.foreground,
                                )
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
            .filter(|&row| {
                shown.notes(editor.list_loading()).is_none() && shown.scroll() + row < shown.len()
            });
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
        let loading = editor.list_loading();
        match shown {
            Shown::Picker(picker) => {
                let (text, spans, _) = input_row(picker, frame);
                lines.push_colored(0, RopeSlice::from(text.as_str()), spans);
            }
            Shown::Explorer(_) => {
                let label = editor.explorer_label().unwrap_or_default();
                let room = Picker::cells(geometry.frame_box.width, frame)
                    .saturating_sub(count.chars().count() + if loading { 4 } else { 2 });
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
            shown.shown_rows(geometry.rows, loading),
            geometry.room,
            loading,
            frame,
            lines,
        );
        let mut index = 0;
        if geometry.hints.is_some() {
            let hints = match shown {
                Shown::Picker(picker) => picker.hints(),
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
            if matches!(pane.body, PreviewBody::Loading) && editor.preview_loading() {
                lines.push(index, LOADING);
            }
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
        let inner = inset(frame_box, BORDER);
        RoundedBox::new(frame_box, CORNER, Corners::ALL).fill(&mut layer.under, frame.theme.border);
        RoundedBox::new(inner, CORNER - BORDER, Corners::ALL)
            .fill(&mut layer.under, frame.theme.picker_background);
        let first = shaped.lines().start;
        let y = frame_box.y + PADDING.1;
        let count_width = shaped.get(1).map_or(0.0, |line| line.width());
        let loading = editor.list_loading();
        let mut count_x = frame_box.x + frame_box.width - PADDING.0 - count_width;
        if loading {
            let size = spinner::width(frame.line_height);
            let x = frame_box.x + frame_box.width - PADDING.0 - size;
            count_x -= size + frame.cell_width;
            spinner::draw(
                (x, y),
                frame.line_height,
                frame.spinner,
                frame.theme.status_foreground,
                frame_box,
                &mut layer.over,
            );
        }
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
            .shown_rows(geometry.rows, loading)
            .min(shaped.len() - 2 - offset);
        if let Shown::Picker(open) = picker {
            group_bands(open, shown, list_y, geometry.list, inner, frame, layer);
        }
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
            push_clipped(&mut layer.under, rect, frame.theme.selection, inner);
        }
        if shown > 0 {
            layer.text.push(TextRun {
                lines: first + 2..first + 2 + shown,
                origin: (frame_box.x + PADDING.0, list_y),
                clip: list_clip,
                color: frame.theme.foreground,
            });
        }
        if let Shown::Picker(open) = picker {
            for (n, row) in drawn_rows(open, shown, geometry.room, frame) {
                let Some(line) = shaped.get(2 + offset + n) else {
                    continue;
                };
                let carets = line.carets();
                let x = frame_box.x + PADDING.0;
                let top = list_y + n as f32 * frame.line_height;
                for chars in row.struck {
                    let (x0, x1) = (carets.x(chars.start), carets.x(chars.end));
                    let rect = Rect::new(
                        x + x0,
                        top + STRIKE_AT * frame.line_height - STRIKE / 2.0,
                        (x1 - x0).max(0.0),
                        STRIKE,
                    );
                    push_clipped(&mut layer.over, rect, frame.theme.foreground, list_clip);
                }
                for guide in row.guides {
                    let color = frame.theme.tree_guide;
                    let pen = Pen {
                        color: if guide.context {
                            faded(color, CONTEXT_GUIDE)
                        } else {
                            color
                        },
                        scale: frame.scale,
                        clip: list_clip,
                    };
                    let cells = Cells {
                        edges: [0, 1, 2].map(|k| x + carets.x(guide.at + k)),
                        top,
                        height: frame.line_height,
                    };
                    pen.draw(guide.guide, cells, &mut layer.shapes);
                }
            }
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
            let clip = clipped(rect, inner).unwrap_or(rect);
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
                    PreviewBody::Message(_) | PreviewBody::Loading => frame.theme.status_foreground,
                    PreviewBody::Text { .. } | PreviewBody::Plain(_) => frame.theme.foreground,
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
        let frame_box = Self::frame_box(area);
        if is_empty(frame_box) {
            return None;
        }
        clipped(Self::caret_rect(editor, area, frame, shaped)?, frame_box)
    }
}

/// The input row: the title's parts, then `> ` or the prefix char and a
/// space, then the query; the title's colors, and the chars before the
/// query.
fn input_row(picker: &Open, frame: &Frame<'_>) -> (String, Vec<ColorSpan>, usize) {
    let mut text = String::new();
    let mut spans = Vec::new();
    for part in picker.title().unwrap_or_default() {
        let start = text.len();
        text.push_str(&part.text);
        let color = match part.on {
            None => None,
            Some(true) => Some(frame.theme.picker_match),
            Some(false) => Some(frame.theme.status_foreground),
        };
        if let Some(color) = color {
            spans.push(ColorSpan {
                bytes: start..text.len(),
                color,
                face: Face::Regular,
            });
        }
        text.push(' ');
    }
    if !text.is_empty() {
        text.push(' ');
    }
    match picker.prefix() {
        Some(prefix) => {
            text.push(prefix.char());
            text.push(' ');
        }
        None => text.push_str(PROMPT),
    }
    let before = text.chars().count();
    text.push_str(picker.query());
    (text, spans, before)
}

/// The list's lines: the notes, or else the rows from the scroll on.
fn list_lines(
    shown: Shown<'_>,
    rows: usize,
    room: usize,
    loading: bool,
    frame: &Frame<'_>,
    lines: &mut Lines,
) {
    if let Some(notes) = shown.notes(loading) {
        for (n, (first, second)) in notes.into_iter().take(rows).enumerate() {
            let (text, color) = match &second {
                Some(second) => (format!("{first:<34}{second}"), frame.theme.picker_match),
                None => (first.clone(), frame.theme.status_foreground),
            };
            let spans = vec![ColorSpan {
                bytes: 0..first.len(),
                color,
                face: Face::Regular,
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
        let widths = layout(columns, widths, room, frame.options.icons);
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
                Shown::Picker(picker) => {
                    let n = picker.row_in_slot(d - picker.scroll());
                    (
                        picker.row(n),
                        picker.item_of(n).is_some_and(|item| picker.is_marked(item)),
                    )
                }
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
            let row = row_text(item, indices, &widths, columns, marks, marked, frame);
            lines.push_colored(d, RopeSlice::from(row.text.as_str()), row.spans);
        }
    }
}

/// The picker's rows shown that strike chars through or draw guides, by
/// row from the scroll.
fn drawn_rows(picker: &Open, rows: usize, room: usize, frame: &Frame<'_>) -> Vec<(usize, RowText)> {
    let columns = picker.kind().columns();
    let marks = picker.kind().marks();
    let room = room.saturating_sub(if marks { MARK.chars().count() } else { 0 });
    let widths = layout(columns, picker.widths(), room, frame.options.icons);
    let mut out = Vec::new();
    for n in 0..rows {
        let at = picker.row_in_slot(n);
        let Some((item, indices)) = picker.row(at) else {
            continue;
        };
        if !item
            .cells
            .iter()
            .any(|cell| matches!(cell.style, CellStyle::Struck | CellStyle::Guides { .. }))
        {
            continue;
        }
        let marked = picker
            .item_of(at)
            .is_some_and(|item| picker.is_marked(item));
        out.push((
            n,
            row_text(item, indices, &widths, columns, marks, marked, frame),
        ));
    }
    out
}

/// The band of each git status group header among the `shown` rows from
/// `list_y`, in `picker-group` and rounded, a little in from its row
/// inside `inner`; a `separator` line over each one after the first row,
/// and under the pinned header in the first row.
#[allow(clippy::cast_precision_loss)]
fn group_bands(
    picker: &Open,
    shown: usize,
    list_y: f32,
    list: Rect,
    inner: Rect,
    frame: &Frame<'_>,
    layer: &mut Layer,
) {
    let left = list.x.max(inner.x);
    let right = (list.x + list.width).min(inner.x + inner.width);
    if right <= left {
        return;
    }
    let pinned = picker.pinned_header().is_some();
    for slot in 0..shown {
        if !picker.is_group_header(picker.row_in_slot(slot)) {
            continue;
        }
        let y = list_y + slot as f32 * frame.line_height;
        let band = Rect::new(
            left + BAND_INSET,
            y + BAND_INSET,
            (right - left - 2.0 * BAND_INSET).max(0.0),
            (frame.line_height - 2.0 * BAND_INSET).max(0.0),
        );
        RoundedBox::new(band, BAND_RADIUS, Corners::ALL)
            .fill(&mut layer.under, frame.theme.picker_group);
        let line_y = match slot {
            0 if pinned => Some(y + frame.line_height - SEPARATOR),
            0 => None,
            _ => Some(y),
        };
        if let Some(line_y) = line_y {
            let line = Rect::new(left, line_y, right - left, SEPARATOR);
            push_clipped(&mut layer.under, line, frame.theme.separator, inner);
        }
    }
}

/// The chars before the name in an edited row: the mark cells, the icon
/// column and the gap.
fn edit_prefix(explorer: &Explorer, room: usize, icons: bool) -> usize {
    let room = room.saturating_sub(MARK.chars().count());
    let widths = layout(&EXPLORER_COLUMNS, explorer.widths(), room, icons);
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
    let entry = explorer
        .row(edit.row)
        .and_then(|(item, _)| item.cells.first())
        .filter(|_| !edit.inserted);
    let (icon, icon_color) = entry.map_or_else(
        || ("+".to_owned(), Some(frame.theme.status_foreground)),
        |cell| {
            (
                cell_text(cell, frame.options.icons).into_owned(),
                style_color(cell.style, frame),
            )
        },
    );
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
            face: Face::Regular,
        });
    } else {
        spans.push(ColorSpan {
            bytes: icon_start..icon_end,
            color: icon_color.unwrap_or(frame.theme.explorer_dir),
            face: Face::Regular,
        });
        if name_start < text.len() {
            spans.push(ColorSpan {
                bytes: name_start..text.len(),
                color: frame.theme.foreground,
                face: Face::Regular,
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

fn style_color(style: CellStyle, frame: &Frame<'_>) -> Option<Rgba> {
    match style {
        CellStyle::Normal | CellStyle::Struck | CellStyle::Remote | CellStyle::Guides { .. } => {
            None
        }
        CellStyle::Dim
        | CellStyle::Fold { .. }
        | CellStyle::Folded
        | CellStyle::Kind { dim: true, .. }
        | CellStyle::Group { dim: true, .. } => Some(frame.theme.status_foreground),
        CellStyle::Kind { kind, dim: false } => kind_capture(kind)
            .and_then(|capture| frame.theme.syntax_style(capture))
            .and_then(|style| style.color),
        CellStyle::Modified | CellStyle::Warning => Some(frame.theme.warning),
        CellStyle::Error => Some(frame.theme.error),
        CellStyle::Info => Some(frame.theme.info),
        CellStyle::Hint => Some(frame.theme.hint),
        CellStyle::Mark => Some(frame.theme.mark),
        CellStyle::Dir => Some(frame.theme.explorer_dir),
        CellStyle::Added => Some(frame.theme.diff_added),
        CellStyle::Changed => Some(frame.theme.diff_changed),
        CellStyle::Deleted => Some(frame.theme.diff_deleted),
        CellStyle::Git(mark) => style_color(mark.name_style(), frame),
        CellStyle::File(icon) => Some(icon.color().map_or(frame.theme.explorer_dir, |color| {
            frame.theme.file_icon(color)
        })),
        CellStyle::Group { group, dim: false } | CellStyle::GroupIcon(group) => {
            Some(group_color(group, frame))
        }
    }
}

/// A git status group's color: the diff color of what its changes do,
/// the status text color for untracked files.
const fn group_color(group: ChangeGroup, frame: &Frame<'_>) -> Rgba {
    match group {
        ChangeGroup::Conflicts => frame.theme.diff_deleted,
        ChangeGroup::Staged => frame.theme.diff_added,
        ChangeGroup::Changes => frame.theme.diff_changed,
        ChangeGroup::Untracked => frame.theme.status_foreground,
    }
}

/// A cell's text as drawn: a kind's tag, a fold marker, a folded mark,
/// a git state's letter, a file's mark, a remote project's or a git
/// status group's empty mark as its icon when `icons`, the rest of the
/// text kept.
fn cell_text(cell: &Cell, icons: bool) -> Cow<'_, str> {
    let swap = |icon: Icon, skip: usize| {
        let rest: String = cell.text.chars().skip(skip).collect();
        Cow::Owned(format!("{}{rest}", icon.querion()))
    };
    match cell.style {
        CellStyle::Kind { kind, .. } if icons => swap(Icon::Symbol(kind), 2),
        CellStyle::Fold { open } if icons => swap(Icon::Fold { open }, 1),
        CellStyle::Git(mark) if icons => swap(Icon::Git(mark), 1),
        CellStyle::File(icon) if icons => Cow::Borrowed(Icon::File(icon).show(true)),
        CellStyle::Remote if icons => Cow::Borrowed(Icon::Remote.show(true)),
        CellStyle::GroupIcon(group) if icons => Cow::Borrowed(Icon::Group(group).show(true)),
        CellStyle::Folded if icons => {
            Cow::Owned(cell.text.replace('…', &Icon::Folded.querion().to_string()))
        }
        _ => Cow::Borrowed(&cell.text),
    }
}

/// A row as drawn: its text, a color per char run, the char ranges
/// struck through and the guide parts drawn over its spaces.
#[derive(Debug, Clone, PartialEq)]
struct RowText {
    text: String,
    spans: Vec<ColorSpan>,
    struck: Vec<Range<usize>>,
    guides: Vec<RowGuide>,
}

/// A guide part drawn from the char `at` of a row over two chars,
/// fainter on a `context` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RowGuide {
    at: usize,
    guide: Guide,
    context: bool,
}

/// What a char of a row draws besides its querion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Extra {
    None,
    Struck,
    /// The first char of a guide part.
    Guide(Guide, bool),
}

/// A char of a column's text with its color and what else it draws.
type Styled = (char, Option<Rgba>, Extra);

/// The styled chars of cell `n`, matched chars and the cell's hits in
/// `picker-match`.
fn styled(cell: &Cell, n: usize, indices: &[CellChar], frame: &Frame<'_>, out: &mut Vec<Styled>) {
    let style = style_color(cell.style, frame);
    for (k, c) in cell_text(cell, frame.options.icons).chars().enumerate() {
        let extra = match cell.style {
            CellStyle::Struck => Extra::Struck,
            CellStyle::Guides { context } if k % 2 == 0 => cell
                .guides
                .get(k / 2)
                .map_or(Extra::None, |&guide| Extra::Guide(guide, context)),
            _ => Extra::None,
        };
        let matched = indices.iter().any(|at| at.cell == n && at.index == k)
            || cell.hits.iter().any(|hit| hit.contains(&k));
        let color = if matched {
            Some(frame.theme.picker_match)
        } else {
            style
        };
        out.push((c, color, extra));
    }
}

/// Whether an inline icon cell of `style` is drawn with a space after
/// it when icons are on.
const fn spaced_icon(style: CellStyle) -> bool {
    matches!(
        style,
        CellStyle::File(_) | CellStyle::Remote | CellStyle::GroupIcon(_)
    )
}

/// A row as drawn: the mark cells, then each shown column's text cut and
/// padded to its width with the gap between, trailing spaces cut. An
/// inline column's text goes before the next column's, cut and padded
/// with it, an inline file icon with a space after it when icons are on;
/// a right-aligned column is padded before its text. Matched
/// chars in `picker-match`.
fn row_text(
    item: &Item,
    indices: &[CellChar],
    widths: &[usize],
    columns: &[Column],
    marks: bool,
    marked: bool,
    frame: &Frame<'_>,
) -> RowText {
    let mut chars: Vec<Styled> = Vec::new();
    if marks {
        let mark = if marked { MARK } else { UNMARKED };
        let color = marked.then_some(frame.theme.picker_match);
        for (k, c) in mark.chars().enumerate() {
            chars.push((c, if k == 0 { color } else { None }, Extra::None));
        }
    }
    let last = widths.iter().rposition(|&width| width > 0);
    let empty = Cell::styled("", CellStyle::Normal);
    let mut first = true;
    let mut lead: Vec<Styled> = Vec::new();
    for (n, (&width, column)) in widths.iter().zip(columns).enumerate() {
        let cell = item.cells.get(n).unwrap_or(&empty);
        if column.inline {
            styled(cell, n, indices, frame, &mut lead);
            if column.icon && frame.options.icons && spaced_icon(cell.style) {
                lead.push((' ', None, Extra::None));
            }
            continue;
        }
        if width == 0 {
            lead.clear();
            continue;
        }
        if !first {
            chars.extend(GAP.chars().map(|c| (c, None, Extra::None)));
        }
        first = false;
        let mut own = std::mem::take(&mut lead);
        styled(cell, n, indices, frame, &mut own);
        let text: String = own.iter().map(|(c, _, _)| c).collect();
        let len = own.len();
        let ellipsis = (len > width).then(|| (style_color(cell.style, frame), Extra::None));
        let (shown, from) = match column.cut {
            Cut::Left => {
                let (shown, offset) = cut_left(&text, width);
                (shown, offset)
            }
            Cut::Right => (cut_right(&text, width).0, 0),
        };
        let kept = shown.chars().count();
        let pad = width.saturating_sub(kept);
        if column.align == Align::Right {
            chars.extend(std::iter::repeat_n((' ', None, Extra::None), pad));
        }
        for (k, c) in shown.chars().enumerate() {
            let at = match column.cut {
                Cut::Left if ellipsis.is_some() => k.checked_sub(1).map(|k| k + 1 + from),
                Cut::Right if ellipsis.is_some() && k + 1 == kept => None,
                Cut::Left | Cut::Right => Some(k),
            };
            let (color, extra) = at.and_then(|at| own.get(at)).map_or_else(
                || ellipsis.unwrap_or((None, Extra::None)),
                |&(_, color, extra)| (color, extra),
            );
            chars.push((c, color, extra));
        }
        if column.align == Align::Left && Some(n) != last {
            chars.extend(std::iter::repeat_n((' ', None, Extra::None), pad));
        }
    }
    while chars.last().is_some_and(|(c, _, _)| c.is_whitespace()) {
        chars.pop();
    }
    joined(chars)
}

/// The styled chars as a row: their text, color runs, struck runs and
/// guide parts.
fn joined(chars: Vec<Styled>) -> RowText {
    let mut text = String::new();
    let mut spans: Vec<ColorSpan> = Vec::new();
    let mut struck: Vec<Range<usize>> = Vec::new();
    let mut guides = Vec::new();
    for (k, (c, color, extra)) in chars.into_iter().enumerate() {
        let start = text.len();
        text.push(c);
        if let Some(color) = color {
            match spans.last_mut() {
                Some(span) if span.bytes.end == start && span.color == color => {
                    span.bytes.end = text.len();
                }
                _ => spans.push(ColorSpan {
                    bytes: start..text.len(),
                    color,
                    face: Face::Regular,
                }),
            }
        }
        match extra {
            Extra::None => {}
            Extra::Struck => match struck.last_mut() {
                Some(range) if range.end == k => range.end = k + 1,
                _ => struck.push(k..k + 1),
            },
            Extra::Guide(guide, context) => guides.push(RowGuide {
                at: k,
                guide,
                context,
            }),
        }
    }
    RowText {
        text,
        spans,
        struck,
        guides,
    }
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
    use querion_editor::{FileColor, FileIcon, PickerKind, Target};

    use super::*;
    use crate::theme::Theme;

    fn frame(theme: &Theme, icons: bool) -> Frame<'_> {
        Frame {
            size: (1600.0, 800.0),
            line_height: 20.0,
            cell_width: 10.0,
            cursor_visible: true,
            theme,
            options: crate::component::Options {
                icons,
                ..crate::component::Options::default()
            },
            places: crate::component::Places::default(),
            logo: None,
            logo_source: None,
            spinner: 0,
            scale: 1.0,
        }
    }

    fn box_of(command: &str) -> Geometry {
        let theme = Theme::default();
        let frame = frame(&theme, true);
        let mut editor = Editor::with_builtin_commands();
        let doc = editor.open_document(
            querion_core::Rope::from_str("fn main() {}\n"),
            Some(std::path::PathBuf::from("/w/a.rs")),
        );
        assert!(editor.show_document(doc).is_ok());
        let invocation = querion_editor::Invocation {
            count: None,
            register: None,
            char: None,
            second_char: None,
            now: std::time::Instant::now(),
        };
        assert!(editor.run(command, invocation).is_ok());
        assert!(editor.picker().is_some(), "{command} opened no picker");
        Picker::geometry_for(&editor, Rect::new(0.0, 0.0, 1600.0, 800.0), &frame)
    }

    #[test]
    fn the_outline_box_is_the_centered_box_with_a_preview() {
        let outline = box_of("symbol_picker");
        let buffers = box_of("buffer_picker");
        assert_eq!(outline.frame_box, buffers.frame_box);
        assert_eq!(outline.frame_box, Rect::new(160.0, 80.0, 1280.0, 640.0));
        assert_eq!(outline.list, buffers.list);
        assert!(outline.preview.is_some());
        assert_eq!(outline.preview, buffers.preview);
    }

    #[test]
    fn the_box_takes_its_share_of_a_very_wide_area() {
        let area = Rect::new(0.0, 0.0, 10000.0, 800.0);
        assert_eq!(
            Picker::frame_box(area),
            Rect::new(1000.0, 80.0, 8000.0, 640.0)
        );
    }

    fn outline_item(name: CellStyle, kind: CellStyle, folded: &str) -> Item {
        Item::new(
            [
                Cell::guides(vec![Guide::Through, Guide::Middle], false),
                Cell::styled("▾ ", CellStyle::Fold { open: true }),
                Cell::styled("fn ", kind),
                Cell::new("run", name, true),
                Cell::styled(folded, CellStyle::Folded),
                Cell::styled("(&self) -> u8", CellStyle::Dim),
                Cell::styled("9", CellStyle::Dim),
            ],
            Target::Path(std::path::PathBuf::from("/a")),
        )
    }

    fn symbols_row(item: &Item, room: usize, icons: bool) -> RowText {
        let theme = Theme::default();
        let frame = frame(&theme, icons);
        let kind = PickerKind::Symbols {
            document: Editor::new().focused_view().document(),
        };
        let columns = kind.columns();
        let widths = layout(columns, &[0, 0, 0, 0, 14, 13, 3], room, true);
        let indices = [CellChar { cell: 3, index: 1 }];
        row_text(item, &indices, &widths, columns, false, false, &frame)
    }

    #[test]
    fn outline_rows_draw_guides_icons_and_a_right_aligned_line() {
        let item = outline_item(
            CellStyle::Normal,
            CellStyle::Kind {
                kind: 12,
                dim: false,
            },
            " …",
        );
        let row = symbols_row(&item, 40, false);
        assert_eq!(row.text, "    ▾ fn run …  (&self) -> u8          9");
        assert_eq!(row.struck, Vec::<Range<usize>>::new());
        let guide = |at, guide| RowGuide {
            at,
            guide,
            context: false,
        };
        assert_eq!(
            row.guides,
            [guide(0, Guide::Through), guide(2, Guide::Middle)]
        );
        let icons = symbols_row(&item, 40, true);
        assert_eq!(
            icons.text,
            "    \u{eab4} \u{ea8c} run \u{ea7c}   (&self) -> u8          9"
        );
        assert_eq!(icons.guides, row.guides);
        let theme = Theme::default();
        let matched = row
            .spans
            .iter()
            .find(|span| span.color == theme.picker_match)
            .map(|span| row.text[span.bytes.clone()].to_owned());
        assert_eq!(matched.as_deref(), Some("u"));
    }

    #[test]
    fn a_narrow_row_cuts_the_detail_then_the_name() {
        let item = outline_item(
            CellStyle::Normal,
            CellStyle::Kind {
                kind: 12,
                dim: false,
            },
            "",
        );
        assert_eq!(
            symbols_row(&item, 26, false).text,
            "    ▾ fn run    (&se…    9"
        );
        let narrow = symbols_row(&item, 12, false);
        assert_eq!(narrow.text, "    ▾ …    9");
        assert_eq!(narrow.guides.len(), 2);
    }

    #[test]
    fn deprecated_names_are_struck_and_context_rows_dim() {
        let theme = Theme::default();
        let item = outline_item(
            CellStyle::Struck,
            CellStyle::Kind {
                kind: 12,
                dim: false,
            },
            "",
        );
        let row = symbols_row(&item, 40, false);
        assert_eq!(row.struck, vec![9..12]);
        let context = outline_item(
            CellStyle::Dim,
            CellStyle::Kind {
                kind: 12,
                dim: true,
            },
            "",
        );
        let mut context = context;
        context.cells[0] = Cell::guides(vec![Guide::Through, Guide::Middle], true);
        let row = symbols_row(&context, 40, false);
        assert!(row.guides.iter().all(|guide| guide.context));
        let tag = row.text.find("fn").unwrap_or_default();
        assert!(
            row.spans
                .iter()
                .any(|span| span.bytes.contains(&tag) && span.color == theme.status_foreground)
        );
        assert_eq!(row.struck, Vec::<Range<usize>>::new());
    }

    #[test]
    fn explorer_rows_draw_the_git_state_and_the_name_in_its_color() {
        use querion_editor::GitMark;
        let theme = Theme::default();
        let cases = [
            (GitMark::Changed, "M", '\u{eade}', theme.diff_changed),
            (GitMark::Renamed, "R", '\u{eae0}', theme.diff_changed),
            (GitMark::Added, "A", '\u{eadc}', theme.diff_added),
            (GitMark::Untracked, "?", '\u{eadc}', theme.status_foreground),
            (GitMark::Deleted, "D", '\u{eadf}', theme.diff_deleted),
            (GitMark::Conflict, "U", '\u{ea6c}', theme.diff_deleted),
        ];
        for (mark, letter, querion, color) in cases {
            let item = Item::new(
                [
                    Cell::icon(FileIcon::Folder),
                    Cell::new("src", mark.name_style(), true),
                    Cell::styled("", CellStyle::Dim),
                    Cell::styled(letter, CellStyle::Git(mark)),
                    Cell::styled("", CellStyle::Normal),
                    Cell::styled("", CellStyle::Normal),
                    Cell::styled("", CellStyle::Normal),
                ],
                Target::Path(std::path::PathBuf::from("/w/src")),
            );
            let mut lengths = Vec::new();
            for (icons, last) in [(false, letter.chars().next()), (true, Some(querion))] {
                let frame = frame(&theme, icons);
                let widths = layout(&EXPLORER_COLUMNS, &[1, 3, 0, 1, 0, 0, 0], 20, icons);
                let row = row_text(&item, &[], &widths, &EXPLORER_COLUMNS, false, false, &frame);
                assert_eq!(row.text.chars().last(), last, "{mark:?}");
                let color_at = |byte: usize| {
                    row.spans
                        .iter()
                        .find(|span| span.bytes.contains(&byte))
                        .map(|span| span.color)
                };
                let name = row.text.find("src").unwrap_or_default();
                let mark_at = row.text.char_indices().last().map_or(0, |(at, _)| at);
                assert_eq!(color_at(name), Some(color), "{mark:?}");
                assert_eq!(color_at(mark_at), Some(color), "{mark:?}");
                assert_eq!(color_at(0), Some(theme.explorer_dir), "{mark:?}");
                lengths.push(row.text.chars().count());
            }
            assert_eq!(lengths[0], lengths[1], "{mark:?}");
        }
    }

    #[test]
    fn a_group_header_shows_its_icon_and_name_in_its_color_and_dims_as_context() {
        use querion_editor::ChangeGroup;
        let theme = Theme::default();
        let columns = PickerKind::GitStatus {
            root: std::path::PathBuf::from("/w"),
        }
        .columns();
        let cases = [
            (ChangeGroup::Conflicts, '\u{ea6c}', theme.diff_deleted),
            (ChangeGroup::Staged, '\u{eab2}', theme.diff_added),
            (ChangeGroup::Changes, '\u{ea73}', theme.diff_changed),
            (ChangeGroup::Untracked, '\u{eb32}', theme.status_foreground),
        ];
        for (group, querion, color) in cases {
            for dim in [false, true] {
                let item = Item::new(
                    [
                        Cell::styled("", CellStyle::Dim),
                        Cell::styled("▾ ", CellStyle::Fold { open: true }),
                        Cell::styled("", CellStyle::GroupIcon(group)),
                        Cell::styled(group.name(), CellStyle::Group { group, dim }),
                        Cell::styled(" 2", CellStyle::Dim),
                        Cell::styled("", CellStyle::Normal),
                        Cell::styled("", CellStyle::Normal),
                    ],
                    Target::Change {
                        group,
                        path: std::path::PathBuf::from("/w"),
                        dir: true,
                    },
                );
                for icons in [false, true] {
                    let frame = frame(&theme, icons);
                    let widths = layout(columns, &[0, 2, 0, 0, 20, 0, 0], 40, icons);
                    let row = row_text(&item, &[], &widths, columns, true, false, &frame);
                    let color_at = |byte: usize| {
                        row.spans
                            .iter()
                            .find(|span| span.bytes.contains(&byte))
                            .map(|span| span.color)
                    };
                    let name = row.text.find(group.name()).unwrap_or_default();
                    let wanted = if dim { theme.status_foreground } else { color };
                    assert_eq!(color_at(name), Some(wanted), "{group:?} {dim} {icons}");
                    let icon = row.text.find(querion);
                    if icons {
                        assert_eq!(icon.and_then(color_at), Some(color), "{group:?}");
                        assert_eq!(
                            row.text,
                            format!("  \u{eab4} {querion} {} 2", group.name()),
                            "{group:?}"
                        );
                    } else {
                        assert_eq!(icon, None);
                        assert_eq!(row.text, format!("  ▾ {} 2", group.name()));
                    }
                }
            }
        }
    }

    fn explorer_row(icon: FileIcon, name: &str) -> Item {
        Item::new(
            [
                Cell::icon(icon),
                Cell::new(name, CellStyle::Normal, true),
                Cell::styled("", CellStyle::Dim),
                Cell::styled("", CellStyle::Normal),
                Cell::styled("", CellStyle::Normal),
                Cell::styled("", CellStyle::Normal),
                Cell::styled("", CellStyle::Normal),
            ],
            Target::Path(std::path::PathBuf::from("/w").join(name)),
        )
    }

    #[test]
    fn explorer_rows_draw_type_icons_in_their_colors() {
        let mut theme = Theme::default();
        let rows = [
            explorer_row(FileIcon::Folder, "src"),
            explorer_row(FileIcon::Rust, "main.rs"),
        ];
        let draw = |theme: &Theme, icons: bool| {
            let frame = frame(theme, icons);
            let widths = layout(&EXPLORER_COLUMNS, &[1, 7, 0, 0, 0, 0, 0], 20, icons);
            rows.iter()
                .map(|item| row_text(item, &[], &widths, &EXPLORER_COLUMNS, false, false, &frame))
                .collect::<Vec<_>>()
        };
        let shown = draw(&theme, true);
        assert_eq!(shown[0].text, "\u{ea83}  src");
        assert_eq!(shown[1].text, "\u{e68b}  main.rs");
        assert_eq!(shown[0].spans[0].color, theme.explorer_dir);
        assert_eq!(shown[1].spans[0].color, theme.file_icon(FileColor::Rust));
        assert_eq!(shown[1].spans[0].bytes, 0..3);
        let plain = draw(&theme, false);
        assert_eq!(plain[0].text, "▸  src");
        assert_eq!(plain[1].text, "   main.rs");
        theme.file_icons[FileColor::Rust.index()] = Rgba::rgb(1, 2, 3);
        assert_eq!(draw(&theme, true)[1].spans[0].color, Rgba::rgb(1, 2, 3));
    }

    #[test]
    fn a_remote_project_row_starts_with_the_remote_icon() {
        let theme = Theme::default();
        let columns = PickerKind::Projects.columns();
        let item = |icon: CellStyle, label: &str| {
            Item::new(
                [Cell::styled("", icon), Cell::matched(label)],
                Target::Path(std::path::PathBuf::from("/")),
            )
        };
        let remote = item(CellStyle::Remote, "ssh://box/srv");
        let local = item(CellStyle::Normal, "/old");
        let draw = |item: &Item, icons: bool| {
            let frame = frame(&theme, icons);
            let widths = layout(columns, &[0, 15], 40, icons);
            row_text(item, &[], &widths, columns, false, false, &frame).text
        };
        assert_eq!(draw(&remote, true), "\u{eb3a} ssh://box/srv");
        assert_eq!(draw(&remote, false), "ssh://box/srv");
        assert_eq!(draw(&local, true), "/old");
    }

    #[test]
    fn status_tree_rows_draw_the_icon_inline_and_the_letter_last() {
        let theme = Theme::default();
        let columns = PickerKind::GitStatus {
            root: std::path::PathBuf::from("/w"),
        }
        .columns();
        let target = Target::Path(std::path::PathBuf::from("/w/src"));
        let folder = Item::new(
            [
                Cell::guides(vec![Guide::Middle], false),
                Cell::styled("▾ ", CellStyle::Fold { open: true }),
                Cell::styled("", CellStyle::File(FileIcon::Folder)),
                Cell::styled("src", CellStyle::Dir),
                Cell::styled("", CellStyle::Normal),
                Cell::styled("", CellStyle::Normal),
                Cell::styled("", CellStyle::Normal),
            ],
            target.clone(),
        );
        let file = Item::new(
            [
                Cell::guides(vec![Guide::Through, Guide::Last], false),
                Cell::styled("  ", CellStyle::Normal),
                Cell::styled("", CellStyle::File(FileIcon::Rust)),
                Cell::styled("b.rs", CellStyle::Normal),
                Cell::styled("", CellStyle::Normal),
                Cell::styled("old.rs", CellStyle::Dim),
                Cell::styled("M", CellStyle::Changed),
            ],
            target,
        );
        let draw = |item: &Item, icons: bool| {
            let frame = frame(&theme, icons);
            let widths = layout(columns, &[0, 0, 0, 0, 12, 6, 1], 23, icons);
            row_text(item, &[], &widths, columns, true, false, &frame)
        };
        let open = Icon::Fold { open: true }.querion();
        assert_eq!(draw(&folder, true).text, format!("    {open} \u{ea83} src"));
        assert_eq!(draw(&file, true).text, "        \u{e68b} b.rs  old.rs  M");
        assert_eq!(draw(&folder, false).text, "    ▾ src");
        assert_eq!(draw(&file, false).text, "        b.rs    old.rs  M");
        let parts = |item: &Item| -> Vec<(usize, Guide)> {
            draw(item, false)
                .guides
                .iter()
                .map(|guide| (guide.at, guide.guide))
                .collect()
        };
        assert_eq!(parts(&folder), [(2, Guide::Middle)]);
        assert_eq!(parts(&file), [(2, Guide::Through), (4, Guide::Last)]);
        let shown = draw(&file, true);
        let color_at = |byte: usize| {
            shown
                .spans
                .iter()
                .find(|span| span.bytes.contains(&byte))
                .map(|span| span.color)
        };
        let icon = shown.text.find('\u{e68b}').unwrap_or_default();
        let letter = shown.text.rfind('M').unwrap_or_default();
        assert_eq!(color_at(icon), Some(theme.file_icon(FileColor::Rust)));
        assert_eq!(color_at(letter), Some(theme.diff_changed));
        let folder = draw(&folder, true);
        let at = folder.text.find('\u{ea83}').unwrap_or_default();
        assert!(
            folder
                .spans
                .iter()
                .any(|span| span.bytes.contains(&at) && span.color == theme.explorer_dir)
        );
    }

    #[test]
    fn commit_tree_rows_draw_counts_dim_before_the_right_aligned_letter() {
        let theme = Theme::default();
        let columns = PickerKind::CommitFiles {
            root: std::path::PathBuf::from("/w"),
            id: querion_editor::ObjectId::parse(&"a".repeat(40)).unwrap_or_else(|| panic!()),
            title: String::new(),
        }
        .columns();
        let target = Target::CommitDir {
            path: std::path::PathBuf::from("/w/src"),
        };
        let folder = Item::new(
            [
                Cell::styled("", CellStyle::Normal),
                Cell::styled("▾ ", CellStyle::Fold { open: true }),
                Cell::styled("", CellStyle::File(FileIcon::Folder)),
                Cell::styled("src", CellStyle::Dir),
                Cell::styled("", CellStyle::Normal),
                Cell::styled("", CellStyle::Normal),
                Cell::styled("+4 −2", CellStyle::Dim),
                Cell::styled("", CellStyle::Normal),
            ],
            target.clone(),
        );
        let file = Item::new(
            [
                Cell::guides(vec![Guide::Last], false),
                Cell::styled("  ", CellStyle::Normal),
                Cell::styled("", CellStyle::File(FileIcon::Rust)),
                Cell::styled("b.rs", CellStyle::Normal),
                Cell::styled("", CellStyle::Normal),
                Cell::styled("old.rs", CellStyle::Dim),
                Cell::styled("+4 −2", CellStyle::Dim),
                Cell::styled("R", CellStyle::Changed),
            ],
            target,
        );
        let frame = frame(&theme, false);
        let widths = layout(columns, &[0, 0, 0, 0, 8, 6, 5, 1], 30, false);
        let draw = |item: &Item| row_text(item, &[], &widths, columns, true, false, &frame);
        assert_eq!(draw(&folder).text, "  ▾ src                 +4 −2");
        let shown = draw(&file);
        assert_eq!(shown.text, "      b.rs  old.rs      +4 −2  R");
        let color_at = |byte: usize| {
            shown
                .spans
                .iter()
                .find(|span| span.bytes.contains(&byte))
                .map(|span| span.color)
        };
        let counts = shown.text.find('+').unwrap_or_default();
        let old = shown.text.find("old").unwrap_or_default();
        assert_eq!(color_at(counts), color_at(old), "dim as the old path");
        assert_ne!(
            color_at(counts),
            color_at(shown.text.find('b').unwrap_or_default())
        );
        assert_eq!(color_at(shown.text.len() - 1), Some(theme.diff_changed));
    }

    #[test]
    fn file_rows_take_an_icon_column_only_with_icons() {
        let theme = Theme::default();
        let columns = PickerKind::Files {
            root: std::path::PathBuf::from("/w"),
        }
        .columns();
        let item = Item::new(
            [Cell::file_icon("src/lib.rs"), Cell::matched("src/lib.rs")],
            Target::Path(std::path::PathBuf::from("/w/src/lib.rs")),
        );
        let lib = [
            CellChar { cell: 1, index: 4 },
            CellChar { cell: 1, index: 5 },
        ];
        let draw = |icons: bool| {
            let frame = frame(&theme, icons);
            let widths = layout(columns, &[0, 10], 30, icons);
            row_text(&item, &lib, &widths, columns, false, false, &frame)
        };
        let shown = draw(true);
        assert_eq!(shown.text, "\u{e68b}  src/lib.rs");
        let color_at = |row: &RowText, byte: usize| {
            row.spans
                .iter()
                .find(|span| span.bytes.contains(&byte))
                .map(|span| span.color)
        };
        assert_eq!(color_at(&shown, 0), Some(theme.file_icon(FileColor::Rust)));
        let at = shown.text.find("li").unwrap_or_default();
        assert_eq!(color_at(&shown, at), Some(theme.picker_match));
        assert_eq!(color_at(&shown, at + 1), Some(theme.picker_match));
        assert_ne!(color_at(&shown, at + 2), Some(theme.picker_match));
        let plain = draw(false);
        assert_eq!(plain.text, "src/lib.rs");
        assert_eq!(color_at(&plain, 4), Some(theme.picker_match));
        assert_eq!(color_at(&plain, 3), None);
    }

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
