use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use querion_core::grapheme::prev_grapheme_boundary;
use querion_core::line_table::LineTable;
use querion_editor::{
    Area, BreadcrumbPart, DocumentId, Editor, Focus, FollowX, Gaps, RowMap, Top, View, ViewId,
    ViewRow,
};
use querion_render::{Layer, Rect, TextSystem};

use crate::breadcrumbs::{Header, Spans};
use crate::component::{BreadcrumbsMode, Component, Frame, Size, Viewport, is_empty, push_clipped};
use crate::grid::GridHeader;
use crate::gutter::Gutter;
use crate::hit::{Bar, HBar, Hit, clamp_into, contains};
use crate::inlay_map::{InlayMap, NO_INLAYS};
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

/// The frame lines a pane's gutter, text, status line, breadcrumbs and
/// grid header pushed.
type PaneLines = (
    Range<usize>,
    Range<usize>,
    Range<usize>,
    Range<usize>,
    Range<usize>,
);

/// Every view of the editor's layout in its own pane: the breadcrumbs
/// on top, the gutter left of the view's text, a scrollbar over the
/// text's right edge and one over its bottom for lines wider than it,
/// the status line below, a separator line between side-by-side panes.
#[derive(Debug, Default)]
pub struct Panes {
    /// The frame lines each pane pushed last.
    ranges: RefCell<Vec<PaneLines>>,
    ticks: TickCache,
    /// Each pane as the last frame drew it.
    drawn: RefCell<Vec<Drawn>>,
    /// Each pane's rows as the last `lines` built them, for the rest of
    /// its frame.
    screens: RefCell<Vec<Kept>>,
    /// Each pane's breadcrumbs as last drawn: the row and its parts.
    crumbs: RefCell<Vec<(Rect, Spans, ViewId)>>,
    /// The part of the breadcrumbs under the pointer.
    hovered: Cell<Option<(ViewId, BreadcrumbPart)>>,
}

/// A pane's rows with what they were built from.
#[derive(Debug)]
struct Kept {
    key: Key,
    screen: Rc<Screen>,
}

/// What a pane's rows are built from but for how far the view is
/// scrolled sideways, which `Editor::follow_x` changes between a
/// frame's `shape` and `render`. Anything else that changes there
/// would change the shaped lines too.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Key {
    view: ViewId,
    document: DocumentId,
    version: u64,
    top: Top,
    blocks: u64,
    inlays: u64,
    wraps: bool,
    area: Rect,
    line_height: f32,
}

impl Key {
    fn of(editor: &Editor, pane: &Pane, line_height: f32) -> Option<Self> {
        let view = editor.view(pane.view).ok()?;
        Some(Self {
            view: pane.view,
            document: view.document(),
            version: editor.document(view.document()).ok()?.version(),
            top: view.anchor(),
            blocks: view.rows().generation(),
            inlays: editor.inlays_generation(pane.view),
            wraps: editor.wraps(pane.view),
            area: pane.text,
            line_height,
        })
    }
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
    inlays: u64,
    wraps: bool,
    /// What each drawn row shows, and for text the char offsets of its
    /// start and end in the text and whether it is its line's last row.
    shown: Vec<(ViewRow, usize, usize, bool)>,
    /// Each drawn row's inlays; none without inlays.
    maps: Vec<InlayMap>,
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
                && editor.inlays_generation(self.view) == self.inlays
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
        let shaped = carets.offset(x - self.text.x + left);
        let at = start + self.map(n).to_buffer(shaped).min(end - start);
        if !last && at >= end && end > start {
            return Some(prev_grapheme_boundary(text, end));
        }
        Some(at)
    }

    fn map(&self, n: usize) -> &InlayMap {
        self.maps.get(n).unwrap_or(&NO_INLAYS)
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
    /// Empty without breadcrumbs.
    header: Rect,
    /// The column names of a result grid; empty for other documents.
    grid_header: Rect,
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

    const fn header(&self) -> Header {
        Header::new(self.view, self.focused)
    }

    const fn grid_header(&self) -> GridHeader {
        GridHeader::new(self.view, self.focused)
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

    /// The pane's rows as the frame keeps them, built again and kept
    /// when the view changed since `lines` built them.
    fn screen(&self, editor: &Editor, pane: &Pane, frame: &Frame<'_>) -> Option<Rc<Screen>> {
        let key = Key::of(editor, pane, frame.line_height)?;
        let mut screens = self.screens.borrow_mut();
        if let Some(kept) = screens.iter().find(|kept| kept.key == key) {
            return Some(Rc::clone(&kept.screen));
        }
        let screen = Rc::new(Screen::new(
            editor,
            pane.view,
            pane.text,
            frame.line_height,
        )?);
        screens.retain(|kept| kept.key.view != pane.view || kept.key.area != pane.text);
        screens.push(Kept {
            key,
            screen: Rc::clone(&screen),
        });
        Some(screen)
    }

    fn record(
        editor: &Editor,
        pane: &Pane,
        screen: &Screen,
        rows: Range<usize>,
        frame: &Frame<'_>,
        measured: Option<FollowX>,
    ) -> Option<Drawn> {
        let view = editor.view(pane.view).ok()?;
        let document = editor.document(view.document()).ok()?;
        let text = document.text().slice(..);
        let table = LineTable::new(text, screen.lines());
        let (total, top_row) = scroll_place(editor, view, screen);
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
                    let (at, len) = table
                        .get(line)
                        .map_or((0, 0), |span| (span.start, span.len()));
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
            inlays: editor.inlays_generation(pane.view),
            wraps: screen.wraps,
            shown: drawn,
            maps: screen.maps.clone(),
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
    /// narrower than its gutter all gutter. The breadcrumbs take the top
    /// of a pane with room for them, a text row and the status line,
    /// then a result grid's header with room for it too.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn panes(editor: &Editor, area: Rect, frame: &Frame<'_>) -> Vec<Pane> {
        let whole = |value: f32| value.max(0.0).floor() as u32;
        let fill = Area::new(0, 0, whole(area.width), whole(area.height));
        let status = StatusBar::height(frame.line_height);
        let header = if frame.options.breadcrumbs == BreadcrumbsMode::Off {
            0.0
        } else {
            Header::height(frame.line_height)
        };
        editor
            .layout()
            .areas(fill, GAPS)
            .into_iter()
            .map(|(view, part)| {
                let area = rect(area, part);
                let status_height = status.min(area.height);
                let header_height = if header + frame.line_height + status_height <= area.height {
                    header
                } else {
                    0.0
                };
                let names = GridHeader::height(frame.line_height);
                let names_height = if editor.grid_of_view(view).is_some()
                    && header_height + names + frame.line_height + status_height <= area.height
                {
                    names
                } else {
                    0.0
                };
                let top = area.y + header_height + names_height;
                let text_height = area.height - status_height - header_height - names_height;
                let gutter = Gutter::width_for(editor, view, frame).min(area.width);
                Pane {
                    view,
                    focused: editor.focused_on() == Focus::View(view),
                    area,
                    header: Rect::new(area.x, area.y, area.width, header_height),
                    grid_header: Rect::new(
                        area.x,
                        area.y + header_height,
                        area.width,
                        names_height,
                    ),
                    gutter: Rect::new(area.x, top, gutter, text_height),
                    text: Rect::new(area.x + gutter, top, area.width - gutter, text_height),
                    status: Rect::new(area.x, top + text_height, area.width, status_height),
                }
            })
            .collect()
    }

    fn scrollbar(
        editor: &Editor,
        pane: &Pane,
        screen: &Screen,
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
        let (_, top) = scroll_place(editor, view, screen);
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
fn scroll_place(editor: &Editor, view: &View, screen: &Screen) -> (usize, usize) {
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
        let mut screens = self.screens.borrow_mut();
        ranges.clear();
        screens.clear();
        for pane in Self::panes(editor, area, frame) {
            let start = lines.len();
            let screen = Screen::new(editor, pane.view, pane.text, frame.line_height);
            let key = Key::of(editor, &pane, frame.line_height);
            if let Some(screen) = &screen {
                pane.gutter()
                    .lines_in(editor, screen, pane.gutter, frame, lines);
            }
            let text = lines.len();
            if let Some(screen) = &screen {
                pane.editor().lines_in(editor, screen, frame, lines);
            }
            if let (Some(screen), Some(key)) = (screen, key) {
                screens.push(Kept {
                    key,
                    screen: Rc::new(screen),
                });
            }
            let status = lines.len();
            pane.status_bar().lines(editor, pane.status, frame, lines);
            let header = lines.len();
            if !is_empty(pane.header) {
                pane.header().lines(editor, frame, lines);
            }
            let names = lines.len();
            if !is_empty(pane.grid_header) {
                pane.grid_header().lines(editor, frame, lines);
            }
            ranges.push((
                start..text,
                text..status,
                status..header,
                header..names,
                names..lines.len(),
            ));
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
        let screens: Vec<Option<Rc<Screen>>> = panes
            .iter()
            .map(|pane| self.screen(editor, pane, frame))
            .collect();
        let mut drawn = self.drawn.borrow_mut();
        drawn.clear();
        drawn.extend(panes.iter().zip(ranges.iter()).zip(&screens).filter_map(
            |((pane, (_, text, _, _, _)), screen)| {
                let screen = screen.as_deref()?;
                let shaped = shaped.part(text.clone());
                let measured = pane
                    .editor()
                    .follow(editor, screen, pane.text, frame, &shaped);
                Self::record(editor, pane, screen, text.clone(), frame, measured)
            },
        ));
        let h_thumbs: Vec<(ViewId, Rect)> = drawn
            .iter()
            .filter_map(|drawn| Some((drawn.view, drawn.h_thumb?.rect)))
            .collect();
        drop(drawn);
        let mut crumbs = self.crumbs.borrow_mut();
        crumbs.clear();
        let hovered = self.hovered.get();
        for ((pane, (gutter, text, status, header, names)), screen) in
            panes.iter().zip(ranges.iter()).zip(&screens)
        {
            if !is_empty(pane.header) {
                let hovered = hovered
                    .filter(|&(view, _)| view == pane.view)
                    .map(|(_, part)| part);
                let spans = pane.header().render(
                    editor,
                    pane.header,
                    frame,
                    &shaped.part(header.clone()),
                    hovered,
                    layer,
                );
                crumbs.push((pane.header, spans, pane.view));
            }
            if !is_empty(pane.grid_header) {
                let text_lines = shaped.part(text.clone());
                let first_row = screen.as_deref().and_then(|screen| {
                    let line = screen.lines().start;
                    Some((line, text_lines.get(0)?))
                });
                pane.grid_header().render(
                    editor,
                    pane.grid_header,
                    pane.text,
                    first_row,
                    frame,
                    &shaped.part(names.clone()),
                    layer,
                );
            }
            if let Some(screen) = screen {
                pane.gutter().render_in(
                    editor,
                    screen,
                    pane.gutter,
                    frame,
                    &shaped.part(gutter.clone()),
                    layer,
                );
                pane.editor().render_in(
                    editor,
                    screen,
                    pane.text,
                    frame,
                    &shaped.part(text.clone()),
                    layer,
                );
                Self::scrollbar(editor, pane, screen, &self.ticks, frame, layer);
            }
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
        if let Some((_, spans, view)) = self
            .crumbs
            .borrow()
            .iter()
            .find(|(row, _, _)| contains(*row, point))
        {
            let part = spans
                .iter()
                .find(|(left, right, _)| *left <= point.0 && point.0 < *right);
            return Some(part.map_or(Hit::None, |&(_, _, part)| Hit::Breadcrumb {
                view: *view,
                part,
            }));
        }
        let drawn = self.drawn.borrow();
        let pane = drawn.iter().find(|drawn| contains(drawn.area, point));
        Some(pane.map_or(Hit::None, |pane| pane.hit(editor, text, point)))
    }

    fn hover(&self, hit: Hit) -> bool {
        let hovered = match hit {
            Hit::Breadcrumb { view, part } => Some((view, part)),
            _ => None,
        };
        self.hovered.replace(hovered) != hovered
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
        let x = drawn.text.x - left + carets.x(drawn.map(n).start(pos - start));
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
        for (pane, (_, text, _, _, _)) in Self::panes(editor, area, frame).iter().zip(ranges.iter())
        {
            let Some(screen) = self.screen(editor, pane, frame) else {
                continue;
            };
            let shaped = shaped.part(text.clone());
            if let Some(measured) = pane
                .editor()
                .follow(editor, &screen, pane.text, frame, &shaped)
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
            .and_then(|(pane, (_, text, _, _, _))| {
                let screen = self.screen(editor, pane, frame)?;
                pane.editor().caret_in(
                    editor,
                    &screen,
                    pane.text,
                    frame,
                    &shaped.part(text.clone()),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;
    use std::path::PathBuf;

    use querion_core::{Rope, Selection};
    use querion_editor::{Axis, Measure};
    use querion_render::{Scene, TextSettings};

    use super::*;
    use crate::compositor::{Compositor, FrameInput};
    use crate::pane::SCREENS_BUILT;
    use crate::theme::Theme;

    const INPUT: FrameInput = FrameInput {
        size: (640.0, 400.0),
        cursor_visible: true,
        spinner: 0,
        scale: 1.0,
    };

    fn text_system() -> TextSystem {
        TextSystem::bundled_only(TextSettings {
            family: "JetBrains Mono".to_owned(),
            font_size: 14.0,
            line_height: 20.0,
            tab_width: 4,
            ligatures: true,
        })
    }

    fn editor_of(text: &str, wrap: bool) -> Editor {
        let mut editor = Editor::with_builtin_commands();
        let empty = editor.focused_view().document();
        let document = editor.open_document(Rope::from_str(text), Some(PathBuf::from("/p/a.txt")));
        editor.open_view(document).expect("a view");
        editor.close_document(empty).expect("closed scratch");
        editor.set_measure(Measure::cells(8.0, 4));
        editor.set_soft_wrap(wrap);
        editor
    }

    fn compositor(editor: &mut Editor, text: &TextSystem) -> Compositor {
        let mut compositor = Compositor::new(Theme::default());
        compositor.push(Box::new(Panes::new()));
        for viewport in compositor.viewports(editor, text, INPUT) {
            editor
                .set_view_size(viewport.view, viewport.rows, viewport.columns)
                .expect("sized");
            editor
                .set_view_width(viewport.view, viewport.width)
                .expect("width");
        }
        compositor
    }

    fn numbered(tail: &str) -> String {
        let mut text = String::new();
        for n in 0..400 {
            let _ = writeln!(text, "line {n}{tail}");
        }
        text
    }

    fn built() -> usize {
        SCREENS_BUILT.with(std::cell::Cell::take)
    }

    /// `shape`, `follows` with their scrolls applied, `render`, the
    /// caret, as the binary draws a frame.
    fn frame(compositor: &mut Compositor, editor: &mut Editor, text: &mut TextSystem) -> Scene {
        compositor.shape(editor, text, INPUT);
        for (view, measured) in compositor.follows(editor, text) {
            editor.follow_x(view, measured).expect("followed");
        }
        let scene = compositor.render(editor, text);
        let _ = compositor.caret();
        scene
    }

    #[test]
    fn a_frame_builds_each_panes_rows_once() {
        let lines = numbered(" of the text");
        for wrap in [false, true] {
            let mut editor = editor_of(&lines, wrap);
            editor.split_view(Axis::Vertical).expect("a split");
            let mut text = text_system();
            let mut compositor = compositor(&mut editor, &text);
            let _ = built();
            frame(&mut compositor, &mut editor, &mut text);
            assert_eq!(built(), 2, "wrap {wrap}");
            compositor.frame(&editor, &mut text, INPUT);
            assert_eq!(built(), 2, "wrap {wrap}");
        }
    }

    #[test]
    fn a_follow_that_scrolls_sideways_draws_what_a_fresh_frame_draws() {
        let long = format!("{}\nshort\n", "word ".repeat(400));
        let mut editor = editor_of(&long, false);
        let view = editor.focused();
        let end = 1500;
        editor
            .set_selection(view, Selection::single(end, end + 1))
            .expect("moved");
        let mut text = text_system();
        let mut compositor = compositor(&mut editor, &text);
        let _ = built();
        let left = editor.view(view).expect("a view").left();
        let scene = frame(&mut compositor, &mut editor, &mut text);
        assert_eq!(built(), 1);
        assert!(editor.view(view).expect("a view").left() > left);
        let mut fresh = Compositor::new(Theme::default());
        fresh.push(Box::new(Panes::new()));
        assert_eq!(scene, fresh.frame(&editor, &mut text, INPUT));
        assert_eq!(compositor.caret(), fresh.caret());
    }

    #[test]
    fn rows_changed_between_shape_and_render_are_built_again() {
        let lines = numbered("");
        let mut editor = editor_of(&lines, false);
        let view = editor.focused();
        let mut text = text_system();
        let mut compositor = compositor(&mut editor, &text);
        compositor.shape(&editor, &mut text, INPUT);
        let _ = built();
        assert!(editor.scroll_view(view, 9).expect("scrolled"));
        compositor.render(&editor, &text);
        let _ = compositor.caret();
        assert_eq!(built(), 1);
        compositor.shape(&editor, &mut text, INPUT);
        compositor.render(&editor, &text);
        assert_eq!(built(), 1);
    }
}
