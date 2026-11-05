use std::cell::RefCell;
use std::ops::Range;

use glyph_editor::{Area, Editor, Gaps, ViewId};
use glyph_render::{Layer, Rect};

use crate::component::{Component, Frame, Size, Viewport, push_clipped};
use crate::lines::{Lines, Shaped};
use crate::pane::EditorPane;
use crate::status_bar::StatusBar;

/// Between side-by-side panes, in logical pixels; stacked panes have none,
/// the status line separates them.
const GAPS: Gaps = Gaps {
    vertical: 1,
    horizontal: 0,
};

/// Every view of the editor's layout in its own pane: the view's text
/// above its status line, a separator line between side-by-side panes.
#[derive(Debug, Default)]
pub struct Panes {
    /// The frame lines each pane's text and status line pushed last.
    ranges: RefCell<Vec<(Range<usize>, Range<usize>)>>,
}

/// One pane's place in the window.
struct Pane {
    view: ViewId,
    focused: bool,
    area: Rect,
    text: Rect,
    status: Rect,
}

impl Pane {
    const fn editor(&self) -> EditorPane {
        EditorPane::new(self.view, self.focused)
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

    /// The panes in layout order over `area` floored to whole pixels; a
    /// pane shorter than its status line is all status line.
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
                Pane {
                    view,
                    focused: editor.focused() == view,
                    area,
                    text: Rect::new(area.x, area.y, area.width, text_height),
                    status: Rect::new(area.x, area.y + text_height, area.width, status_height),
                }
            })
            .collect()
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
    fn size(&self, _frame: &Frame<'_>) -> Size {
        Size::Fill
    }

    fn viewports(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, out: &mut Vec<Viewport>) {
        for pane in Self::panes(editor, area, frame) {
            out.push(pane.editor().viewport(editor, pane.text, frame));
        }
    }

    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines) {
        let mut ranges = self.ranges.borrow_mut();
        ranges.clear();
        for pane in Self::panes(editor, area, frame) {
            let start = lines.len();
            pane.editor().lines(editor, pane.text, frame, lines);
            let middle = lines.len();
            pane.status_bar().lines(editor, pane.status, frame, lines);
            ranges.push((start..middle, middle..lines.len()));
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
        let ranges = self.ranges.borrow();
        for (pane, (text, status)) in panes.iter().zip(ranges.iter()) {
            pane.editor()
                .render(editor, pane.text, frame, &shaped.part(text.clone()), layer);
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
            .and_then(|(pane, (text, _))| {
                pane.editor()
                    .caret(editor, pane.text, frame, &shaped.part(text.clone()))
            })
    }
}
