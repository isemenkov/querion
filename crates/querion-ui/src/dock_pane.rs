use std::cell::RefCell;

use querion_core::RopeSlice;
use querion_editor::dock::{BOTTOM_MIN, SIDE_MIN};
use querion_editor::{DockSide, Editor, Focus, Panel, PanelId, PanelList, PanelRow};
use querion_render::{ColorSpan, Face, Layer, Quad, Rect, Rgba, TextRun, TextSystem};

use crate::component::{Component, Frame, Size, clipped, is_empty, push_clipped};
use crate::hit::{Hit, contains};
use crate::icons::Icon;
use crate::lines::{Lines, Shaped};
use crate::minibuffer::Minibuffer;
use crate::picker::cut_right;
use crate::rounded::{CORNER, Corners, RoundedBox, inset};
use crate::status_bar::StatusBar;
use crate::tab_bar::TabBar;
use querion_render::convert;

/// The line around a dock.
const BORDER: f32 = 1.0;
/// Above and below the text of a row.
const ROW_PAD: f32 = 2.0;
/// The band over the pane-facing border a drag resizes the dock from.
const EDGE_BAND: f32 = 6.0;
const UNDERLINE: f32 = 2.0;
const BAR_WIDTH: f32 = 2.0;
/// The panes keep at least these many columns and rows.
const MIN_PANE_COLUMNS: f32 = 20.0;
const MIN_PANE_ROWS: f32 = 3.0;
const GAP: &str = "  ";

/// One dock: a header row with a tab per panel, or the filter line
/// while one is typed, over the active panel's rows, framed by a 1 px
/// border with the corners towards the panes rounded.
#[derive(Debug)]
pub struct DockPane {
    side: DockSide,
    drawn: RefCell<Drawn>,
}

/// What the last frame drew where, for hits.
#[derive(Debug, Default, Clone)]
struct Drawn {
    edge: Option<Rect>,
    header: Rect,
    tabs: Vec<(f32, f32, PanelId)>,
    rows_top: f32,
    row_height: f32,
    rows: usize,
}

/// The text of one drawn row.
#[derive(Debug, Clone)]
struct RowText {
    text: String,
    colors: Vec<ColorSpan>,
    right: String,
}

impl DockPane {
    #[must_use]
    pub fn new(side: DockSide) -> Self {
        Self {
            side,
            drawn: RefCell::new(Drawn::default()),
        }
    }

    #[must_use]
    pub fn row_height(line_height: f32) -> f32 {
        line_height + 2.0 * ROW_PAD
    }

    fn active<'a>(&self, editor: &'a Editor) -> Option<&'a Panel> {
        let dock = editor.docks().get(self.side);
        dock.is_shown()
            .then_some(dock.active())
            .flatten()
            .and_then(|id| editor.panel(id))
    }

    fn focused(&self, editor: &Editor) -> bool {
        matches!(editor.focused_on(), Focus::Panel(id) if editor.docks().side_of(id) == Some(self.side))
    }

    /// The rect inside the border.
    fn content(area: Rect) -> Rect {
        inset(area, BORDER)
    }

    /// The border line towards the panes.
    fn edge(&self, area: Rect) -> Rect {
        match self.side {
            DockSide::Left => Rect::new(area.x + area.width - BORDER, area.y, BORDER, area.height),
            DockSide::Right => Rect::new(area.x, area.y, BORDER, area.height),
            DockSide::Bottom => Rect::new(area.x, area.y, area.width, BORDER),
        }
    }

    /// The corners towards the panes.
    fn corners(&self) -> Corners {
        match self.side {
            DockSide::Left => Corners::RIGHT,
            DockSide::Right => Corners::LEFT,
            DockSide::Bottom => Corners::TOP,
        }
    }

    /// The list rows and the columns that fit `area`.
    fn cells(area: Rect, frame: &Frame<'_>) -> (usize, usize) {
        if is_empty(area) || frame.cell_width <= 0.0 {
            return (0, 0);
        }
        let content = Self::content(area);
        let row = Self::row_height(frame.line_height);
        let rows = convert::usize_from_f32((content.height / row).floor()).saturating_sub(1);
        let columns = convert::usize_from_f32((content.width / frame.cell_width).floor());
        (rows, columns)
    }

    /// The tab labels: the title, then the count when there is one.
    fn tabs(&self, editor: &Editor) -> Vec<(PanelId, String)> {
        editor
            .docks()
            .get(self.side)
            .panels()
            .iter()
            .filter_map(|&id| editor.panel(id))
            .map(|panel| (panel.id(), panel.title().to_owned()))
            .collect()
    }
}

/// The px each dock takes after the shrink rules, `None` for one not
/// drawn: the panes keep 20 columns and 3 rows; the bottom dock shrinks
/// to its minimum, then the right, then the left; then they are not
/// drawn in that order.
fn plan(editor: &Editor, frame: &Frame<'_>) -> [Option<f32>; 3] {
    let docks = editor.docks();
    let cell = frame.cell_width;
    let row = DockPane::row_height(frame.line_height);
    let side_px = |cells: u16| f32::from(cells) * cell + 2.0 * BORDER;
    let bottom_px = |rows: u16| (f32::from(rows) + 1.0) * row + 2.0 * BORDER;
    let shown = |side: DockSide| docks.get(side).is_shown();
    let width = frame.size.0.max(0.0);
    let height = (frame.size.1 - Minibuffer::height(frame.line_height)).max(0.0);
    let mut left = shown(DockSide::Left).then(|| side_px(docks.get(DockSide::Left).size()));
    let mut right = shown(DockSide::Right).then(|| side_px(docks.get(DockSide::Right).size()));
    let room = width - MIN_PANE_COLUMNS * cell;
    let over =
        |left: Option<f32>, right: Option<f32>| left.unwrap_or(0.0) + right.unwrap_or(0.0) - room;
    for shrink_right in [true, false] {
        let excess = over(left, right);
        if excess <= 0.0 {
            break;
        }
        let dock = if shrink_right { &mut right } else { &mut left };
        if let Some(px) = dock {
            *px = (*px - excess).max(side_px(SIDE_MIN));
        }
    }
    if over(left, right) > 0.0 {
        right = None;
    }
    if over(left, right) > 0.0 {
        left = None;
    }
    let tabs = if TabBar::shown(frame.options.tab_bar, editor.tabs().len()) {
        TabBar::height(frame.line_height)
    } else {
        0.0
    };
    let panes = MIN_PANE_ROWS * frame.line_height + StatusBar::height(frame.line_height);
    let middle = height - tabs - panes;
    let bottom = shown(DockSide::Bottom)
        .then(|| bottom_px(docks.get(DockSide::Bottom).size()))
        .map(|px| px.min(middle).max(bottom_px(BOTTOM_MIN)))
        .filter(|&px| px <= middle);
    [left, right, bottom]
}

/// A row as drawn in `columns` cells: indentation, chevron, icon, the
/// label cut with `…` and the detail dimmed as room allows; the
/// right column apart, never cut.
fn row_text(row: &PanelRow, columns: usize, frame: &Frame<'_>) -> RowText {
    let theme = frame.theme;
    let dim = theme.status_inactive_foreground;
    let mut text = String::new();
    let mut colors: Vec<ColorSpan> = Vec::new();
    let mut push = |text: &mut String, part: &str, color: Option<Rgba>| {
        let start = text.len();
        text.push_str(part);
        if let Some(color) = color
            && !part.is_empty()
        {
            colors.push(ColorSpan {
                bytes: start..text.len(),
                color,
                face: Face::Regular,
            });
        }
    };
    push(&mut text, &"  ".repeat(usize::from(row.depth)), None);
    if let Some(expanded) = row.chevron {
        push(&mut text, if expanded { "▾ " } else { "▸ " }, Some(dim));
    }
    if let Some(icon) = row.icon
        && frame.options.icons
    {
        let querion = format!("{} ", Icon::Tree(icon).show(true));
        push(&mut text, &querion, Some(dim));
    }
    let right = row.right.chars().count();
    let used = text.chars().count();
    let room = columns
        .saturating_sub(used)
        .saturating_sub(if right > 0 { right + 1 } else { 0 });
    let (label, kept) = cut_right(&row.label, room);
    let start = text.len();
    let base = if row.dim {
        Some(dim)
    } else {
        row.label_color.map(|color| Rgba(color.0))
    };
    for (n, (byte, c)) in label.char_indices().enumerate() {
        let matched = n < kept && row.spans.contains(&n);
        let color = if matched {
            Some(theme.picker_match)
        } else {
            base
        };
        if let Some(color) = color {
            let bytes = start + byte..start + byte + c.len_utf8();
            match colors.last_mut() {
                Some(last) if last.bytes.end == bytes.start && last.color == color => {
                    last.bytes.end = bytes.end;
                }
                _ => colors.push(ColorSpan {
                    bytes,
                    color,
                    face: Face::Regular,
                }),
            }
        }
    }
    text.push_str(&label);
    let left = room.saturating_sub(label.chars().count());
    if !row.detail.is_empty() && left > GAP.len() {
        let (detail, _) = cut_right(&row.detail, left - GAP.len());
        text.push_str(GAP);
        let start = text.len();
        text.push_str(&detail);
        colors.push(ColorSpan {
            bytes: start..text.len(),
            color: dim,
            face: Face::Regular,
        });
    }
    RowText {
        text,
        colors,
        right: row.right.clone(),
    }
}

impl Component for DockPane {
    fn size(&self, editor: &Editor, frame: &Frame<'_>) -> Size {
        let [left, right, bottom] = plan(editor, frame);
        match self.side {
            DockSide::Left => Size::Side(DockSide::Left, left.unwrap_or(0.0)),
            DockSide::Right => Size::Side(DockSide::Right, right.unwrap_or(0.0)),
            DockSide::Bottom => Size::Inner(bottom.unwrap_or(0.0)),
        }
    }

    fn dock_size(
        &self,
        _editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
    ) -> Option<(DockSide, usize, usize)> {
        let (rows, columns) = Self::cells(area, frame);
        Some((self.side, rows, columns))
    }

    fn dock_cells(
        &self,
        side: DockSide,
        area: Rect,
        frame: &Frame<'_>,
        (x, y): (f32, f32),
    ) -> Option<u16> {
        if side != self.side || is_empty(area) || frame.cell_width <= 0.0 {
            return None;
        }
        let cells = match side {
            DockSide::Left => (x - area.x - 2.0 * BORDER) / frame.cell_width,
            DockSide::Right => (area.x + area.width - x - 2.0 * BORDER) / frame.cell_width,
            DockSide::Bottom => {
                (area.y + area.height - y - 2.0 * BORDER) / Self::row_height(frame.line_height)
                    - 1.0
            }
        };
        Some(convert::u16_from_f32(
            cells.round().clamp(0.0, f32::from(u16::MAX)),
        ))
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        let Some(panel) = self.active(editor).filter(|_| !is_empty(area)) else {
            return;
        };
        let list = panel.list();
        let mut n = 0;
        if list.is_filtering() {
            lines.push(n, &format!("/ {}", list.filter().unwrap_or_default()));
            n += 1;
        } else {
            for (_, label) in self.tabs(editor) {
                lines.push(n, &label);
                n += 1;
            }
        }
        let (_, columns) = Self::cells(area, frame);
        let room = columns.saturating_sub(2);
        for row in list.shown() {
            let drawn = row_text(&row, room, frame);
            lines.push_colored(n, RopeSlice::from(drawn.text.as_str()), drawn.colors);
            lines.push(n + 1, &drawn.right);
            n += 2;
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
        let mut drawn = self.drawn.borrow_mut();
        *drawn = Drawn::default();
        let Some(panel) = self.active(editor).filter(|_| !is_empty(area)) else {
            return;
        };
        let theme = frame.theme;
        let list = panel.list();
        RoundedBox::new(area, CORNER, self.corners()).fill(&mut layer.under, theme.border);
        drawn.edge = Some(self.edge(area));
        let content = Self::content(area);
        let paint = Paint {
            frame,
            shaped,
            inner: RoundedBox::new(content, CORNER - BORDER, self.corners()),
            content,
            row: Self::row_height(frame.line_height),
            pad: frame.cell_width,
            first: shaped.lines().start,
            focused: self.focused(editor),
        };
        paint.inner.fill(&mut layer.under, theme.panel_background);
        let header = Rect::new(
            content.x,
            content.y,
            content.width,
            paint.row.min(content.height),
        );
        paint.push(&mut layer.under, header, theme.status_background, content);
        drawn.header = header;
        let n = if list.is_filtering() {
            paint.filter(list, header, layer);
            1
        } else {
            let active = editor.docks().get(self.side).active();
            paint.tabs(&self.tabs(editor), active, header, layer, &mut drawn)
        };
        paint.rows(list, header, n, layer, &mut drawn);
    }

    fn caret(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        _shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        let panel = self.active(editor).filter(|_| !is_empty(area))?;
        if !self.focused(editor) {
            return None;
        }
        let cursor = panel.list().filter_cursor()?;
        let content = Self::content(area);
        let x =
            content.x + frame.cell_width + convert::f32_from_usize(2 + cursor) * frame.cell_width;
        Some(Rect::new(
            x,
            content.y + ROW_PAD,
            BAR_WIDTH,
            frame.line_height,
        ))
    }

    fn hit(
        &self,
        _editor: &Editor,
        area: Rect,
        _frame: &Frame<'_>,
        _text: &TextSystem,
        point: (f32, f32),
    ) -> Option<Hit> {
        let drawn = self.drawn.borrow();
        let edge = drawn.edge?;
        let half = EDGE_BAND / 2.0;
        let band = match self.side {
            DockSide::Left | DockSide::Right => {
                Rect::new(edge.x + BORDER / 2.0 - half, edge.y, EDGE_BAND, edge.height)
            }
            DockSide::Bottom => {
                Rect::new(edge.x, edge.y + BORDER / 2.0 - half, edge.width, EDGE_BAND)
            }
        };
        if contains(band, point) {
            return Some(Hit::DockEdge { side: self.side });
        }
        if !contains(area, point) {
            return None;
        }
        if contains(drawn.header, point) {
            let hit = drawn
                .tabs
                .iter()
                .find(|(left, right, _)| *left <= point.0 && point.0 < *right)
                .map_or(Hit::None, |&(_, _, panel)| Hit::PanelTab {
                    side: self.side,
                    panel,
                });
            return Some(hit);
        }
        if drawn.row_height > 0.0 && point.1 >= drawn.rows_top {
            let row =
                convert::usize_from_f32(((point.1 - drawn.rows_top) / drawn.row_height).floor());
            if row < drawn.rows {
                return Some(Hit::Panel {
                    side: self.side,
                    row,
                });
            }
        }
        Some(Hit::None)
    }
}

/// What the parts of an open panel are drawn with.
struct Paint<'a> {
    frame: &'a Frame<'a>,
    shaped: &'a Shaped<'a>,
    inner: RoundedBox,
    content: Rect,
    row: f32,
    pad: f32,
    first: usize,
    focused: bool,
}

impl Paint<'_> {
    fn push(&self, quads: &mut Vec<Quad>, rect: Rect, color: Rgba, clip: Rect) {
        if let Some(rect) = clipped(rect, clip) {
            self.inner.push(quads, rect, color);
        }
    }

    const fn text_y(top: f32) -> f32 {
        top + ROW_PAD
    }

    fn filter(&self, list: &PanelList, header: Rect, layer: &mut Layer) {
        let (frame, theme) = (self.frame, self.frame.theme);
        layer.text.push(TextRun {
            lines: self.first..self.first + 1,
            origin: (self.content.x + self.pad, Self::text_y(header.y)),
            clip: header,
            color: theme.foreground,
        });
        if self.focused
            && frame.cursor_visible
            && let Some(cursor) = list.filter_cursor()
        {
            let x =
                self.content.x + self.pad + convert::f32_from_usize(2 + cursor) * frame.cell_width;
            let bar = Rect::new(x, Self::text_y(header.y), BAR_WIDTH, frame.line_height);
            push_clipped(&mut layer.over, bar, theme.cursor, header);
        }
    }

    /// The tabs of the dock's panels, `active` marked; how many lines of
    /// the shaped text they took.
    fn tabs(
        &self,
        tabs: &[(PanelId, String)],
        active: Option<PanelId>,
        header: Rect,
        layer: &mut Layer,
        drawn: &mut Drawn,
    ) -> usize {
        let (theme, pad, first) = (self.frame.theme, self.pad, self.first);
        let mut x = self.content.x;
        for (n, (id, _)) in tabs.iter().enumerate() {
            let width = self.shaped.get(n).map_or(0.0, |line| line.width()) + 2.0 * pad;
            let tab = Rect::new(x, header.y, width, header.height);
            let current = Some(*id) == active;
            if current {
                self.push(&mut layer.under, tab, theme.panel_background, header);
                if self.focused {
                    let bar = Rect::new(x, header.y + header.height - UNDERLINE, width, UNDERLINE);
                    self.push(&mut layer.under, bar, theme.line_number_current, header);
                }
            }
            layer.text.push(TextRun {
                lines: first + n..first + n + 1,
                origin: (x + pad, Self::text_y(header.y)),
                clip: Rect::new(
                    tab.x,
                    tab.y,
                    tab.width.min(header.x + header.width - tab.x).max(0.0),
                    tab.height,
                ),
                color: if current {
                    theme.status_foreground
                } else {
                    theme.status_inactive_foreground
                },
            });
            drawn.tabs.push((x, x + width, *id));
            x += width;
        }
        tabs.len()
    }

    /// The rows, from line `n` of the shaped text on.
    fn rows(
        &self,
        list: &PanelList,
        header: Rect,
        mut n: usize,
        layer: &mut Layer,
        drawn: &mut Drawn,
    ) {
        let (theme, content, row, first) = (self.frame.theme, self.content, self.row, self.first);
        let rows_top = header.y + header.height;
        let rows_area = Rect::new(
            content.x,
            rows_top,
            content.width,
            (content.y + content.height - rows_top).max(0.0),
        );
        drawn.rows_top = rows_top;
        drawn.row_height = row;
        let shown = list.shown();
        drawn.rows = shown.len();
        let selected = list.selected().checked_sub(list.scroll());
        for (i, shown_row) in shown.iter().enumerate() {
            let top = rows_top + convert::f32_from_usize(i) * row;
            let rect = Rect::new(content.x, top, content.width, row);
            if let Some(tint) = shown_row.tint {
                self.push(&mut layer.under, rect, Rgba(tint.0), rows_area);
            }
            if Some(i) == selected {
                let color = if self.focused {
                    theme.selection
                } else {
                    theme.current_line
                };
                self.push(&mut layer.under, rect, color, rows_area);
            }
            layer.text.push(TextRun {
                lines: first + n..first + n + 1,
                origin: (content.x + self.pad, Self::text_y(top)),
                clip: rows_area,
                color: theme.foreground,
            });
            let width = self.shaped.get(n + 1).map_or(0.0, |line| line.width());
            layer.text.push(TextRun {
                lines: first + n + 1..first + n + 2,
                origin: (
                    content.x + content.width - self.pad - width,
                    Self::text_y(top),
                ),
                clip: rows_area,
                color: theme.status_inactive_foreground,
            });
            n += 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Theme;

    fn frame(theme: &Theme, size: (f32, f32)) -> Frame<'_> {
        Frame {
            size,
            line_height: 20.0,
            cell_width: 10.0,
            cursor_visible: true,
            theme,
            options: crate::component::Options::default(),
            places: crate::component::Places::default(),
            logo: None,
            logo_source: None,
            spinner: 0,
            scale: 1.0,
        }
    }

    fn row(label: &str, detail: &str, right: &str) -> PanelRow {
        let editor = Editor::new();
        let panel = editor
            .panel_of(querion_editor::PanelKind::Database)
            .unwrap_or_else(|| panic!("no panel"));
        let mut row = panel.list().rows()[0].clone();
        row.depth = 1;
        row.chevron = Some(true);
        row.label = label.to_owned();
        row.detail = detail.to_owned();
        row.right = right.to_owned();
        row.icon = None;
        row.dim = false;
        row
    }

    #[test]
    fn labels_are_cut_and_the_right_column_never() {
        let theme = Theme::default();
        let frame = frame(&theme, (400.0, 300.0));
        let drawn = row_text(&row("a long message", "rustc", "12:4"), 20, &frame);
        assert_eq!(drawn.text, "  ▾ a long mes…");
        assert_eq!(drawn.right, "12:4");
        let drawn = row_text(&row("short", "rustc E1", "1:1"), 40, &frame);
        assert_eq!(drawn.text, "  ▾ short  rustc E1");
        let drawn = row_text(&row("short", "rustc", "1:1"), 13, &frame);
        assert_eq!(drawn.text, "  ▾ short");
    }

    #[test]
    fn a_connection_s_name_is_drawn_in_its_color_unless_dimmed() {
        let theme = Theme::default();
        let frame = frame(&theme, (400.0, 300.0));
        let mut colored = row("shop", "postgres", "");
        colored.label_color = Some(querion_config::Color::rgb(0xff, 0, 0));
        let drawn = row_text(&colored, 40, &frame);
        let start = drawn
            .text
            .find("shop")
            .unwrap_or_else(|| panic!("{}", drawn.text));
        assert!(
            drawn.colors.iter().any(|span| span.bytes == (start..start + 4)
                && span.color == Rgba::rgb(0xff, 0, 0)),
            "{:?}",
            drawn.colors
        );
        colored.dim = true;
        let drawn = row_text(&colored, 40, &frame);
        assert!(
            drawn
                .colors
                .iter()
                .all(|span| span.color != Rgba::rgb(0xff, 0, 0))
        );
    }

    #[test]
    fn cells_are_rounded_from_a_drag() {
        let theme = Theme::default();
        let frame = frame(&theme, (400.0, 300.0));
        let left = DockPane::new(DockSide::Left);
        let area = Rect::new(0.0, 0.0, 121.0, 200.0);
        assert_eq!(
            left.dock_cells(DockSide::Left, area, &frame, (150.0, 10.0)),
            Some(15)
        );
        assert_eq!(
            left.dock_cells(DockSide::Left, area, &frame, (154.0, 10.0)),
            Some(15)
        );
        assert_eq!(
            left.dock_cells(DockSide::Left, area, &frame, (157.0, 10.0)),
            Some(16)
        );
        assert_eq!(
            left.dock_cells(DockSide::Right, area, &frame, (1.0, 1.0)),
            None
        );
        let right = DockPane::new(DockSide::Right);
        let area = Rect::new(279.0, 0.0, 121.0, 200.0);
        assert_eq!(
            right.dock_cells(DockSide::Right, area, &frame, (200.0, 10.0)),
            Some(20)
        );
        let bottom = DockPane::new(DockSide::Bottom);
        let area = Rect::new(0.0, 100.0, 400.0, 97.0);
        assert_eq!(
            bottom.dock_cells(DockSide::Bottom, area, &frame, (5.0, 100.0)),
            Some(3)
        );
        assert_eq!(
            bottom.dock_cells(DockSide::Bottom, area, &frame, (5.0, 400.0)),
            Some(0)
        );
    }

    #[test]
    fn rows_and_columns_fit_the_area() {
        let theme = Theme::default();
        let frame = frame(&theme, (400.0, 300.0));
        assert_eq!(
            DockPane::cells(Rect::new(0.0, 0.0, 122.0, 242.0), &frame),
            (9, 12)
        );
        assert_eq!(
            DockPane::cells(Rect::new(0.0, 0.0, 400.0, 98.0), &frame),
            (3, 39)
        );
        assert_eq!(DockPane::cells(Rect::default(), &frame), (0, 0));
    }
}
