use std::cell::RefCell;
use std::ops::Range;

use glyph_core::grapheme::prev_grapheme_boundary;
use glyph_core::position::line_content_len;
use glyph_editor::{
    Area, DocumentId, Editor, Focus, FollowX, Gaps, RowMap, Top, View, ViewId, ViewRow,
};
use glyph_render::{Layer, Rect, TextSystem};

use crate::component::{Component, Frame, Size, Viewport, push_clipped};
use crate::gutter::Gutter;
use crate::hit::{Bar, HBar, Hit, clamp_into, contains};
use crate::lines::{Lines, Shaped};
use crate::pane::{EditorPane, Screen, TOP_PADDING};
use crate::scrollbar::{self, TickCache};
use crate::status_bar::StatusBar;

/// Between side-by-side panes, in logical pixels; stacked panes have none,
/// the status line separates them.
const GAPS: Gaps = Gaps {
    vertical: 1,
    horizontal: 0,
};

/// The frame lines a pane's gutter, text and status line pushed.
type PaneLines = (Range<usize>, Range<usize>, Range<usize>);

/// Every view of the editor's layout in its own pane: the gutter left of
/// the view's text, a scrollbar over the text's right edge and one over
/// its bottom for lines wider than it, the status line below, a
/// separator line between side-by-side panes.
#[derive(Debug, Default)]
pub struct Panes {
    /// The frame lines each pane pushed last.
    ranges: RefCell<Vec<PaneLines>>,
    ticks: TickCache,
    /// Each pane as the last frame drew it.
    drawn: RefCell<Vec<Drawn>>,
}

/// A pane as drawn: its places, what its text showed, its thumb.
#[derive(Debug, Clone)]
struct Drawn {
    view: ViewId,
    document: DocumentId,
    version: u64,
    top: Top,
    /// The first drawn row as the scrollbar counts: its row, its line
    /// while the view wraps.
    top_row: usize,
    blocks: u64,
    wraps: bool,
    /// What each drawn row shows, and for text the char offsets of its
    /// start and end in the text and whether it is its line's last row.
    shown: Vec<(ViewRow, usize, usize, bool)>,
    area: Rect,
    gutter: Rect,
    text: Rect,
    status: Rect,
    /// The frame's shaped lines of the drawn rows.
    rows: Range<usize>,
    /// Each drawn row's top.
    ys: Vec<f32>,
    line_height: f32,
    thumb: Option<Thumb>,
    h_thumb: Option<HThumb>,
}

/// A horizontal scrollbar thumb as drawn, with the text width it stood
/// for and the area's.
#[derive(Debug, Clone, Copy)]
struct HThumb {
    rect: Rect,
    track: Rect,
    /// The band a press takes the bar in.
    bar: Rect,
    extent: f32,
    width: f32,
}

impl HThumb {
    fn new(text: Rect, measured: FollowX, left: f32) -> Option<Self> {
        let extent = scrollbar::h_extent(measured.widest, text.width, left, measured.cell)?;
        let track = scrollbar::h_track(text);
        let (at, length) =
            scrollbar::h_thumb(extent, text.width, left, track.width, 2.0 * measured.cell)?;
        let top = track.y - scrollbar::MARGIN;
        Some(Self {
            rect: Rect::new(track.x + at, track.y, length, track.height),
            track,
            bar: Rect::new(track.x, top, track.width, text.y + text.height - top),
            extent,
            width: text.width,
        })
    }

    fn left_at(&self, x: f32, grab: f32) -> Option<f32> {
        let free = self.track.width - self.rect.width;
        scrollbar::left_at(self.extent, self.width, free, x - grab - self.track.x)
    }
}

/// A scrollbar thumb as drawn, with the rows of the text and of the view
/// it stood for.
#[derive(Debug, Clone, Copy)]
struct Thumb {
    rect: Rect,
    bar: Rect,
    total: usize,
    rows: usize,
}

impl Thumb {
    fn free(&self) -> f32 {
        self.bar.height - self.rect.height
    }

    fn top_at(&self, y: f32, grab: f32) -> Option<usize> {
        scrollbar::top_at(self.total, self.rows, self.free(), y - grab - self.bar.y)
    }
}

impl Drawn {
    /// Whether the view still shows what was drawn.
    fn current(&self, editor: &Editor) -> bool {
        editor.view(self.view).is_ok_and(|view| {
            view.document() == self.document
                && view.anchor() == self.top
                && view.rows().generation() == self.blocks
                && editor.wraps(self.view) == self.wraps
                && editor
                    .document(self.document)
                    .is_ok_and(|doc| doc.version() == self.version)
        })
    }

    /// The text row under `y`: the top padding counts to the first row,
    /// a gap to the row below it, and below the drawn rows they go on one
    /// line height apart.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn row(&self, y: f32) -> usize {
        if self.line_height <= 0.0 {
            return 0;
        }
        if let Some(n) = self.ys.iter().position(|&top| y < top + self.line_height) {
            return n;
        }
        let below = self
            .ys
            .last()
            .map_or(self.text.y + TOP_PADDING, |&top| top + self.line_height);
        self.ys.len() + ((y - below) / self.line_height).floor().max(0.0) as usize
    }

    /// The drawn row under `y` and what it shows; `None` below the last
    /// row of the text.
    fn shown_at(&self, y: f32) -> Option<(usize, ViewRow)> {
        if self.row(y) >= self.shown.len() {
            return None;
        }
        let n = self.row(y).min(self.rows.len().checked_sub(1)?);
        Some((n, self.shown.get(n)?.0))
    }

    /// The char offset nearest `point` inside the text area; the start
    /// of the line below a virtual row. Right of a row that is not its
    /// line's last, the row's last grapheme.
    fn pos(&self, editor: &Editor, shaped: &TextSystem, (x, y): (f32, f32)) -> Option<usize> {
        let document = editor.document(self.document).ok()?;
        let text = document.text().slice(..);
        let Some((n, row)) = self.shown_at(y) else {
            return Some(text.len_chars());
        };
        if let ViewRow::Virtual { line, .. } = row {
            return Some(if line < text.len_lines() {
                text.line_to_char(line)
            } else {
                text.len_chars()
            });
        }
        let (_, start, end, last) = self.shown[n];
        let carets = shaped.visible_line(self.rows.start + n)?.carets();
        let left = editor.view(self.view).map_or(0.0, View::left);
        let at = start + carets.offset(x - self.text.x + left).min(end - start);
        if !last && at >= end && end > start {
            return Some(prev_grapheme_boundary(text, end));
        }
        Some(at)
    }

    fn hit(&self, editor: &Editor, shaped: &TextSystem, point: (f32, f32)) -> Hit {
        let view = self.view;
        if !self.current(editor) {
            return Hit::None;
        }
        if let Some(thumb) = self.thumb
            && contains(thumb.bar, point)
        {
            let part = if contains(thumb.rect, point) {
                Bar::Thumb {
                    grab: point.1 - thumb.rect.y,
                }
            } else {
                let grab = thumb.rect.height / 2.0;
                Bar::Track {
                    top: thumb.top_at(point.1, grab).unwrap_or(self.top_row),
                    grab,
                }
            };
            return Hit::Scrollbar { view, part };
        }
        if let Some(thumb) = self.h_thumb
            && contains(thumb.bar, point)
        {
            let part = if contains(
                Rect::new(
                    thumb.rect.x,
                    thumb.bar.y,
                    thumb.rect.width,
                    thumb.bar.height,
                ),
                point,
            ) {
                HBar::Thumb {
                    grab: point.0 - thumb.rect.x,
                }
            } else {
                let grab = thumb.rect.width / 2.0;
                let left = editor.view(view).map_or(0.0, View::left);
                HBar::Track {
                    left: thumb.left_at(point.0, grab).unwrap_or(left),
                    grab,
                }
            };
            return Hit::HScrollbar { view, part };
        }
        if contains(self.text, point) {
            if let Some((_, ViewRow::Virtual { line, index })) = self.shown_at(point.1) {
                return Hit::Virtual { view, line, index };
            }
            return self
                .pos(editor, shaped, point)
                .map_or(Hit::None, |pos| Hit::Text { view, pos });
        }
        if contains(self.gutter, point) {
            let lines = editor
                .document(self.document)
                .map_or(1, |doc| doc.text().len_lines());
            let row = self.shown.get(self.row(point.1)).map(|shown| shown.0);
            return match row {
                Some(ViewRow::Line { line, .. }) => Hit::Gutter { view, line },
                Some(ViewRow::Virtual { line, index }) => Hit::Virtual { view, line, index },
                None => Hit::Gutter {
                    view,
                    line: lines - 1,
                },
            };
        }
        if contains(self.status, point) {
            return Hit::Status { view };
        }
        Hit::None
    }
}

/// One pane's place in the window.
struct Pane {
    view: ViewId,
    focused: bool,
    area: Rect,
    gutter: Rect,
    text: Rect,
    status: Rect,
}

impl Pane {
    const fn editor(&self) -> EditorPane {
        EditorPane::new(self.view, self.focused)
    }

    const fn gutter(&self) -> Gutter {
        Gutter::new(self.view, self.focused)
    }

    const fn status_bar(&self) -> StatusBar {
        StatusBar::new(self.view)
    }
}

impl Panes {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn drawn(&self, view: ViewId) -> Option<Drawn> {
        self.drawn
            .borrow()
            .iter()
            .find(|drawn| drawn.view == view)
            .cloned()
    }

    fn record(
        editor: &Editor,
        pane: &Pane,
        rows: Range<usize>,
        frame: &Frame<'_>,
        measured: Option<FollowX>,
    ) -> Option<Drawn> {
        let view = editor.view(pane.view).ok()?;
        let document = editor.document(view.document()).ok()?;
        let text = document.text().slice(..);
        let screen = Screen::new(editor, pane.view, pane.text, frame.line_height)?;
        let (total, top_row) = scroll_place(editor, view, &screen);
        let shown_rows = EditorPane::rows(pane.text, frame.line_height);
        let shown = if screen.wraps {
            screen.lines().len().min(shown_rows)
        } else {
            shown_rows
        };
        let thumb = scrollbar::thumb(total, shown, top_row, pane.text.height, frame.line_height)
            .map(|(at, height)| {
                let x = scrollbar::bar_x(pane.text);
                let left = x - scrollbar::MARGIN;
                let right = pane.text.x + pane.text.width;
                Thumb {
                    rect: Rect::new(left, pane.text.y + at, right - left, height),
                    bar: Rect::new(left, pane.text.y, right - left, pane.text.height),
                    total,
                    rows: shown,
                }
            });
        let count = screen.rows.len();
        let drawn: Vec<(ViewRow, usize, usize, bool)> = screen
            .rows
            .iter()
            .zip(&screen.spans)
            .map(|(&row, &(start, end, last))| match row {
                ViewRow::Line { line, .. } => {
                    let at = text.line_to_char(line);
                    let len = line_content_len(text, line).unwrap_or_default();
                    let end = if last { len } else { end };
                    (row, at + start, at + end, last)
                }
                ViewRow::Virtual { .. } => (row, 0, 0, true),
            })
            .collect();
        let h_thumb = if screen.wraps {
            None
        } else {
            measured.and_then(|measured| HThumb::new(pane.text, measured, view.left()))
        };
        Some(Drawn {
            view: pane.view,
            document: view.document(),
            version: document.version(),
            top: view.anchor(),
            top_row,
            blocks: view.rows().generation(),
            wraps: screen.wraps,
            shown: drawn,
            area: pane.area,
            gutter: pane.gutter,
            text: pane.text,
            status: pane.status,
            rows: rows.start..rows.start + count.min(rows.len()),
            ys: screen.ys.clone(),
            line_height: frame.line_height,
            thumb,
            h_thumb,
        })
    }

    /// The panes in layout order over `area` floored to whole pixels; a
    /// pane shorter than its status line is all status line, one
    /// narrower than its gutter all gutter.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn panes(editor: &Editor, area: Rect, frame: &Frame<'_>) -> Vec<Pane> {
        let whole = |value: f32| value.max(0.0).floor() as u32;
        let fill = Area::new(0, 0, whole(area.width), whole(area.height));
        let status = StatusBar::height(frame.line_height);
        editor
            .layout()
            .areas(fill, GAPS)
            .into_iter()
            .map(|(view, part)| {
                let area = rect(area, part);
                let status_height = status.min(area.height);
                let text_height = area.height - status_height;
                let gutter = Gutter::width_for(editor, view, frame).min(area.width);
                Pane {
                    view,
                    focused: editor.focused_on() == Focus::View(view),
                    area,
                    gutter: Rect::new(area.x, area.y, gutter, text_height),
                    text: Rect::new(area.x + gutter, area.y, area.width - gutter, text_height),
                    status: Rect::new(area.x, area.y + text_height, area.width, status_height),
                }
            })
            .collect()
    }

    fn scrollbar(
        editor: &Editor,
        pane: &Pane,
        ticks: &TickCache,
        frame: &Frame<'_>,
        layer: &mut Layer,
    ) {
        let Ok(view) = editor.view(pane.view) else {
            return;
        };
        let Ok(document) = editor.document(view.document()) else {
            return;
        };
        let hits = editor
            .search_hits()
            .filter(|hits| hits.document() == view.document());
        let Some(screen) = Screen::new(editor, pane.view, pane.text, frame.line_height) else {
            return;
        };
        let (_, top) = scroll_place(editor, view, &screen);
        let rows = EditorPane::rows(pane.text, frame.line_height);
        let unwrapped = RowMap::default();
        let (shown, map) = if screen.wraps {
            (screen.lines().len().min(rows), &unwrapped)
        } else {
            (rows, view.rows())
        };
        scrollbar::draw(
            ticks,
            pane.view,
            view.document(),
            document,
            hits,
            (shown, top),
            map,
            pane.focused,
            pane.text,
            frame,
            &mut layer.over,
        );
    }
}

/// The scrollbar's whole and the first drawn row in it: rows, or lines
/// while the view wraps.
fn scroll_place(editor: &Editor, view: &View, screen: &Screen<'_>) -> (usize, usize) {
    let lines = editor
        .document(view.document())
        .map_or(1, |doc| doc.text().len_lines());
    if screen.wraps {
        (lines, screen.top.line.min(lines - 1))
    } else {
        (view.rows().total(lines), view.top_row(lines))
    }
}

#[allow(clippy::cast_precision_loss)]
fn rect(origin: Rect, part: Area) -> Rect {
    Rect::new(
        origin.x + part.x as f32,
        origin.y + part.y as f32,
        part.width as f32,
        part.height as f32,
    )
}

/// The columns right of the panes, inside `right`, that no pane covers,
/// as 1 px lines over each pane's height.
fn separators(panes: &[Pane], right: f32) -> Vec<Rect> {
    panes
        .iter()
        .filter_map(|pane| {
            let x = pane.area.x + pane.area.width;
            let (top, bottom) = (pane.area.y, pane.area.y + pane.area.height);
            let covered = panes.iter().any(|other| {
                other.area.x <= x
                    && x < other.area.x + other.area.width
                    && other.area.y < bottom
                    && top < other.area.y + other.area.height
            });
            (x + 1.0 <= right && !covered).then(|| Rect::new(x, top, 1.0, pane.area.height))
        })
        .collect()
}

impl Component for Panes {
    fn size(&self, _editor: &Editor, _frame: &Frame<'_>) -> Size {
        Size::Fill
    }

    fn viewports(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, out: &mut Vec<Viewport>) {
        for pane in Self::panes(editor, area, frame) {
            out.push(pane.editor().viewport(pane.text, frame));
        }
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        let mut ranges = self.ranges.borrow_mut();
        ranges.clear();
        for pane in Self::panes(editor, area, frame) {
            let start = lines.len();
            pane.gutter().lines(editor, pane.gutter, frame, lines);
            let text = lines.len();
            pane.editor().lines(editor, pane.text, frame, lines);
            let status = lines.len();
            pane.status_bar().lines(editor, pane.status, frame, lines);
            ranges.push((start..text, text..status, status..lines.len()));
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
        let panes = Self::panes(editor, area, frame);
        let views: Vec<ViewId> = panes.iter().map(|pane| pane.view).collect();
        self.ticks.keep(&views);
        let ranges = self.ranges.borrow();
        let mut drawn = self.drawn.borrow_mut();
        drawn.clear();
        drawn.extend(
            panes
                .iter()
                .zip(ranges.iter())
                .filter_map(|(pane, (_, text, _))| {
                    let measured =
                        pane.editor()
                            .follow(editor, pane.text, frame, &shaped.part(text.clone()));
                    Self::record(editor, pane, text.clone(), frame, measured)
                }),
        );
        let h_thumbs: Vec<(ViewId, Rect)> = drawn
            .iter()
            .filter_map(|drawn| Some((drawn.view, drawn.h_thumb?.rect)))
            .collect();
        drop(drawn);
        for (pane, (gutter, text, status)) in panes.iter().zip(ranges.iter()) {
            pane.gutter().render(
                editor,
                pane.gutter,
                frame,
                &shaped.part(gutter.clone()),
                layer,
            );
            pane.editor()
                .render(editor, pane.text, frame, &shaped.part(text.clone()), layer);
            Self::scrollbar(editor, pane, &self.ticks, frame, layer);
            if let Some(&(_, thumb)) = h_thumbs.iter().find(|(view, _)| *view == pane.view) {
                scrollbar::draw_h(thumb, pane.focused, pane.text, frame, &mut layer.over);
            }
            pane.status_bar().render(
                editor,
                pane.status,
                frame,
                &shaped.part(status.clone()),
                layer,
            );
        }
        let right = area.x + area.width.max(0.0).floor();
        for line in separators(&panes, right) {
            push_clipped(&mut layer.under, line, frame.theme.separator, area);
        }
    }

    fn hit(
        &self,
        editor: &Editor,
        area: Rect,
        _frame: &Frame<'_>,
        text: &TextSystem,
        point: (f32, f32),
    ) -> Option<Hit> {
        if !contains(area, point) {
            return None;
        }
        let drawn = self.drawn.borrow();
        let pane = drawn.iter().find(|drawn| contains(drawn.area, point));
        Some(pane.map_or(Hit::None, |pane| pane.hit(editor, text, point)))
    }

    fn text_at(
        &self,
        editor: &Editor,
        text: &TextSystem,
        view: ViewId,
        point: (f32, f32),
    ) -> Option<usize> {
        let drawn = self.drawn(view)?;
        if !drawn.current(editor) {
            return None;
        }
        drawn.pos(editor, text, clamp_into(drawn.text, point)?)
    }

    fn place(&self, editor: &Editor, text: &TextSystem, view: ViewId, pos: usize) -> Option<Rect> {
        let drawn = self.drawn(view)?;
        if !drawn.current(editor) {
            return None;
        }
        let document = editor.document(drawn.document).ok()?;
        let rope = document.text().slice(..);
        if pos > rope.len_chars() {
            return None;
        }
        let line = rope.char_to_line(pos);
        let n = drawn.shown.iter().position(|&(row, start, end, last)| {
            matches!(row, ViewRow::Line { line: at, .. } if at == line)
                && start <= pos
                && (pos < end || last)
        })?;
        if n >= drawn.rows.len() {
            return None;
        }
        let (_, start, _, _) = drawn.shown[n];
        let carets = text.visible_line(drawn.rows.start + n)?.carets();
        let left = editor.view(view).ok()?.left();
        let cell = text.cell_width();
        let x = drawn.text.x - left + carets.x(pos - start);
        let x = x
            .min(drawn.text.x + drawn.text.width - cell)
            .max(drawn.text.x);
        let y = *drawn.ys.get(n)?;
        (y < drawn.text.y + drawn.text.height).then(|| Rect::new(x, y, cell, drawn.line_height))
    }

    fn text_area(&self, view: ViewId) -> Option<Rect> {
        self.drawn(view).map(|drawn| drawn.text)
    }

    fn scrollbar_top(&self, view: ViewId, y: f32, grab: f32) -> Option<usize> {
        self.drawn(view)?.thumb?.top_at(y, grab)
    }

    fn scrollbar_left(&self, view: ViewId, x: f32, grab: f32) -> Option<f32> {
        self.drawn(view)?.h_thumb?.left_at(x, grab)
    }

    fn follows(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        out: &mut Vec<(ViewId, FollowX)>,
    ) {
        let ranges = self.ranges.borrow();
        for (pane, (_, text, _)) in Self::panes(editor, area, frame).iter().zip(ranges.iter()) {
            if let Some(measured) =
                pane.editor()
                    .follow(editor, pane.text, frame, &shaped.part(text.clone()))
            {
                out.push((pane.view, measured));
            }
        }
    }

    fn caret(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        let panes = Self::panes(editor, area, frame);
        let ranges = self.ranges.borrow();
        panes
            .iter()
            .zip(ranges.iter())
            .find(|(pane, _)| pane.focused)
            .and_then(|(pane, (_, text, _))| {
                pane.editor()
                    .caret(editor, pane.text, frame, &shaped.part(text.clone()))
            })
    }
}
