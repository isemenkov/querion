use std::borrow::Cow;

use querion_core::RopeSlice;
use querion_core::grapheme::{snap_to_grapheme_next, snap_to_grapheme_prev};
use querion_editor::picker::{GAP, layout, unknown_column};
use querion_editor::{Cell, CellChar, CellStyle, Column, Cut, Editor, Item, Picker as Open};
use querion_render::{ColorSpan, Face, Layer, Rect, Rgba, TextRun, TextSystem};

use crate::component::{Component, Frame, Over, Size, clipped, is_empty, push_clipped};
use crate::hit::{Hit, contains};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};
use crate::rounded::{CORNER, Corners, RoundedBox, inset};
use crate::spinner;
use querion_render::convert;

const PADDING: (f32, f32) = (8.0, 4.0);
const BAR_WIDTH: f32 = 2.0;
const PROMPT: &str = "> ";
const WIDTH_SHARE: f32 = 0.8;
const HEIGHT_SHARE: f32 = 0.8;
const BORDER: f32 = 1.0;
const MARK: &str = "● ";
const UNMARKED: &str = "  ";
const LOADING: &str = "loading…";

/// The rows the list shows from its scroll on, at most `rows`: the
/// loading note while no rows came yet with `loading`.
fn shown_rows(picker: &Open, rows: usize, loading: bool) -> usize {
    if loading && picker.is_empty() {
        1.min(rows)
    } else {
        picker.len().saturating_sub(picker.scroll()).min(rows)
    }
}

/// Where the parts of the picker box go in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Geometry {
    frame_box: Rect,
    /// The list rows' area, under the input row.
    list: Rect,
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
/// marked. The hint row lists the kind's keys at the bottom.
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
    fn rows(frame_box: Rect, line_height: f32, hints: bool) -> usize {
        if line_height <= 0.0 {
            return 0;
        }
        let rows = convert::usize_from_f32(
            ((frame_box.height - 2.0 * PADDING.1 - line_height) / line_height)
                .floor()
                .max(0.0),
        );
        rows.saturating_sub(usize::from(hints && rows > 1))
    }

    /// The cells `width` has room for inside the padding.
    fn cells(width: f32, frame: &Frame<'_>) -> usize {
        if frame.cell_width > 0.0 {
            convert::usize_from_f32(
                ((width - 2.0 * PADDING.0) / frame.cell_width)
                    .floor()
                    .max(1.0),
            )
        } else {
            usize::MAX
        }
    }

    /// The parts of the box.
    fn geometry(area: Rect, frame: &Frame<'_>) -> Geometry {
        let hints = frame.options.picker_hints;
        let frame_box = Self::frame_box(area);
        let rows = Self::rows(frame_box, frame.line_height, hints);
        let top = frame_box.y + PADDING.1 + frame.line_height;
        let height = convert::f32_from_usize(rows) * frame.line_height;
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
            list: Rect::new(frame_box.x, top, frame_box.width, height),
            hints,
            rows,
            room: Self::cells(frame_box.width, frame),
        }
    }

    /// The query's caret bar, before clipping.
    fn caret_rect(
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        let picker = editor.picker()?;
        let frame_box = Self::frame_box(area);
        let chars = input_row(picker, frame).2 + picker.cursor();
        let x = shaped.get(0)?.carets().x(chars);
        Some(Rect::new(
            frame_box.x + PADDING.0 + x,
            frame_box.y + PADDING.1,
            BAR_WIDTH,
            frame.line_height,
        ))
    }

    fn count(picker: &Open) -> String {
        let marked = match picker.marked_count() {
            0 => String::new(),
            n => format!("{n} marked · "),
        };
        let column = unknown_column(picker.query(), picker.kind().columns())
            .map_or_else(String::new, |message| format!("{message} · "));
        let count = picker.note().map_or_else(
            || format!("{}/{}", picker.matched(), picker.total()),
            str::to_owned,
        );
        format!("{column}{marked}{count}")
    }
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
        let picker = editor.picker()?;
        let geometry = Self::geometry(area, frame);
        if !contains(geometry.frame_box, point) {
            return None;
        }
        let loading = editor.list_loading() && picker.is_empty();
        let row = contains(geometry.list, point)
            .then(|| row_at(geometry.list, frame.line_height, point.1))
            .flatten()
            .filter(|&row| !loading && picker.scroll() + row < picker.len());
        Some(Hit::Picker { row })
    }

    fn picker_rows(&self, area: Rect, frame: &Frame<'_>) -> Option<usize> {
        Some(Self::geometry(area, frame).rows)
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        let Some(picker) = editor.picker() else {
            return;
        };
        let geometry = Self::geometry(area, frame);
        if is_empty(geometry.frame_box) {
            return;
        }
        let loading = editor.list_loading();
        let (text, spans, _) = input_row(picker, frame);
        lines.push_colored(0, RopeSlice::from(text.as_str()), spans);
        lines.push(1, &Self::count(picker));
        list_lines(
            picker,
            shown_rows(picker, geometry.rows, loading),
            geometry.room,
            loading,
            frame,
            lines,
        );
        if geometry.hints.is_some() {
            let room = Picker::cells(geometry.frame_box.width, frame);
            lines.push(0, &cut_right(&picker.hints(), room).0);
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
        let Some(picker) = editor.picker() else {
            return;
        };
        let geometry = Self::geometry(area, frame);
        let frame_box = geometry.frame_box;
        if is_empty(frame_box) || shaped.len() < 2 {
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
        let list_y = geometry.list.y;
        let list_clip = clipped(geometry.list, frame_box).unwrap_or(geometry.list);
        let shown = shown_rows(picker, geometry.rows, loading).min(shaped.len() - 2);
        if let Some(selected) = picker.selected()
            && let Some(n) = selected.checked_sub(picker.scroll())
            && n < shown
        {
            let rect = Rect::new(
                frame_box.x,
                list_y + convert::f32_from_usize(n) * frame.line_height,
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
        let next = first + 2 + shown;
        if let Some(rect) = geometry.hints
            && next < shaped.lines().end
        {
            layer.text.push(TextRun {
                lines: next..next + 1,
                origin: (frame_box.x + PADDING.0, rect.y),
                clip: frame_box,
                color: frame.theme.status_foreground,
            });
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

/// The list's lines: the loading note, or else the rows from the
/// scroll on.
fn list_lines(
    picker: &Open,
    rows: usize,
    room: usize,
    loading: bool,
    frame: &Frame<'_>,
    lines: &mut Lines,
) {
    if loading && picker.is_empty() {
        if rows > 0 {
            let spans = vec![ColorSpan {
                bytes: 0..LOADING.len(),
                color: frame.theme.status_foreground,
                face: Face::Regular,
            }];
            lines.push_colored(0, RopeSlice::from(LOADING), spans);
        }
        return;
    }
    let columns = picker.kind().columns();
    let marks = picker.kind().marks();
    let room = room.saturating_sub(if marks { MARK.chars().count() } else { 0 });
    let widths = layout(columns, picker.widths(), room, frame.options.icons);
    for n in picker.scroll()..picker.scroll() + rows {
        let Some((item, indices)) = picker.row(n) else {
            continue;
        };
        let marked = picker.item_of(n).is_some_and(|item| picker.is_marked(item));
        let row = row_text(item, indices, &widths, columns, marks, marked, frame);
        lines.push_colored(n, RopeSlice::from(row.text.as_str()), row.spans);
    }
}

/// The list row under `y`, from the top of the rows shown.
fn row_at(list: Rect, line_height: f32, y: f32) -> Option<usize> {
    if line_height <= 0.0 || y < list.y {
        return None;
    }
    Some(convert::usize_from_f32(
        ((y - list.y) / line_height).floor(),
    ))
}

fn style_color(style: CellStyle, frame: &Frame<'_>) -> Option<Rgba> {
    match style {
        CellStyle::Normal | CellStyle::Swatch(_) => None,
        CellStyle::Dim => Some(frame.theme.status_foreground),
        CellStyle::Modified | CellStyle::Warning => Some(frame.theme.warning),
        CellStyle::Error => Some(frame.theme.error),
        CellStyle::Info => Some(frame.theme.info),
        CellStyle::Hint => Some(frame.theme.hint),
        CellStyle::Mark => Some(frame.theme.picker_match),
        CellStyle::File(icon) => Some(
            icon.color()
                .map_or(frame.theme.foreground, |color| frame.theme.file_icon(color)),
        ),
    }
}

/// A cell's text as drawn: a file's mark as its icon when `icons`, the
/// rest kept.
fn cell_text(cell: &Cell, icons: bool) -> Cow<'_, str> {
    match cell.style {
        CellStyle::File(icon) if icons => Cow::Borrowed(Icon::File(icon).show(true)),
        _ => Cow::Borrowed(&cell.text),
    }
}

/// A row as drawn: its text and a color per char run.
#[derive(Debug, Clone, PartialEq)]
struct RowText {
    text: String,
    spans: Vec<ColorSpan>,
}

/// A char of a column's text with its color.
type Styled = (char, Option<Rgba>);

/// The styled chars of cell `n`, matched chars in `picker-match`.
fn styled(cell: &Cell, n: usize, indices: &[CellChar], frame: &Frame<'_>, out: &mut Vec<Styled>) {
    let style = style_color(cell.style, frame);
    for (k, c) in cell_text(cell, frame.options.icons).chars().enumerate() {
        let matched = indices.iter().any(|at| at.cell == n && at.index == k);
        let color = match cell.style {
            _ if matched => Some(frame.theme.picker_match),
            CellStyle::Swatch([red, green, blue]) if k == 0 => Some(Rgba::rgb(red, green, blue)),
            _ => style,
        };
        out.push((c, color));
    }
}

/// A row as drawn: the mark cells, then each shown column's text cut and
/// padded to its width with the gap between, trailing spaces cut.
/// Matched chars in `picker-match`.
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
            chars.push((c, if k == 0 { color } else { None }));
        }
    }
    let last = widths.iter().rposition(|&width| width > 0);
    let empty = Cell::styled("", CellStyle::Normal);
    let mut first = true;
    for (n, (&width, column)) in widths.iter().zip(columns).enumerate() {
        if width == 0 {
            continue;
        }
        let cell = item.cells.get(n).unwrap_or(&empty);
        if !first {
            chars.extend(GAP.chars().map(|c| (c, None)));
        }
        first = false;
        let mut own = Vec::new();
        styled(cell, n, indices, frame, &mut own);
        let text: String = own.iter().map(|(c, _)| c).collect();
        let ellipsis = (own.len() > width).then(|| style_color(cell.style, frame));
        let (shown, from) = match column.cut {
            Cut::Left => cut_left(&text, width),
            Cut::Right => (cut_right(&text, width).0, 0),
        };
        let kept = shown.chars().count();
        for (k, c) in shown.chars().enumerate() {
            let at = match column.cut {
                Cut::Left if ellipsis.is_some() => k.checked_sub(1).map(|k| k + 1 + from),
                Cut::Right if ellipsis.is_some() && k + 1 == kept => None,
                Cut::Left | Cut::Right => Some(k),
            };
            let color = at
                .and_then(|at| own.get(at))
                .map_or_else(|| ellipsis.flatten(), |&(_, color)| color);
            chars.push((c, color));
        }
        if Some(n) != last {
            chars.extend(std::iter::repeat_n((' ', None), width.saturating_sub(kept)));
        }
    }
    while chars.last().is_some_and(|(c, _)| c.is_whitespace()) {
        chars.pop();
    }
    joined(chars)
}

/// The styled chars as a row: their text and color runs.
fn joined(chars: Vec<Styled>) -> RowText {
    let mut text = String::new();
    let mut spans: Vec<ColorSpan> = Vec::new();
    for (c, color) in chars {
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
    }
    RowText { text, spans }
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
    use querion_editor::{FileColor, PickerKind, Target};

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

    #[test]
    fn the_box_is_centered_in_the_area() {
        let theme = Theme::default();
        let geometry = Picker::geometry(Rect::new(0.0, 0.0, 1600.0, 800.0), &frame(&theme, true));
        assert_eq!(geometry.frame_box, Rect::new(160.0, 80.0, 1280.0, 640.0));
        assert_eq!(geometry.list.width, geometry.frame_box.width);
    }

    #[test]
    fn the_box_takes_its_share_of_a_very_wide_area() {
        let area = Rect::new(0.0, 0.0, 10000.0, 800.0);
        assert_eq!(
            Picker::frame_box(area),
            Rect::new(1000.0, 80.0, 8000.0, 640.0)
        );
    }

    #[test]
    fn file_rows_take_an_icon_column_only_with_icons() {
        let theme = Theme::default();
        let columns = PickerKind::Files {
            root: std::path::PathBuf::from("/w"),
        }
        .columns();
        let item = Item::new(
            [Cell::file_icon("src/q.sql"), Cell::matched("src/q.sql")],
            Target::Path(std::path::PathBuf::from("/w/src/q.sql")),
        );
        let matched = [
            CellChar { cell: 1, index: 4 },
            CellChar { cell: 1, index: 5 },
        ];
        let draw = |icons: bool| {
            let frame = frame(&theme, icons);
            let widths = layout(columns, &[0, 10], 30, icons);
            row_text(&item, &matched, &widths, columns, false, false, &frame)
        };
        let shown = draw(true);
        assert_eq!(shown.text, "\u{e64d}  src/q.sql");
        let color_at = |row: &RowText, byte: usize| {
            row.spans
                .iter()
                .find(|span| span.bytes.contains(&byte))
                .map(|span| span.color)
        };
        assert_eq!(
            color_at(&shown, 0),
            Some(theme.file_icon(FileColor::Config))
        );
        let at = shown.text.find("q.").unwrap_or_default();
        assert_eq!(color_at(&shown, at), Some(theme.picker_match));
        assert_eq!(color_at(&shown, at + 1), Some(theme.picker_match));
        assert_ne!(color_at(&shown, at + 2), Some(theme.picker_match));
        let plain = draw(false);
        assert_eq!(plain.text, "src/q.sql");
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
    }
}
