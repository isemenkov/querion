use querion_editor::{BreadcrumbPart, DockSide, DocumentId, PanelId, ViewId};
use querion_render::Rect;

/// What lies under a point of the last drawn frame, for the binary to
/// act on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    /// A char offset in the view's document: the grapheme boundary
    /// nearest the point on its row, the line's end right of its text,
    /// the text's end below its last line.
    Text {
        view: ViewId,
        pos: usize,
    },
    Gutter {
        view: ViewId,
        line: usize,
    },
    /// Row `index` of the blocks above `line` in the view's text or
    /// gutter; `line` is the line count after the last line.
    Virtual {
        view: ViewId,
        line: usize,
        index: usize,
    },
    Scrollbar {
        view: ViewId,
        part: Bar,
    },
    /// The horizontal scrollbar over the bottom of the view's text.
    HScrollbar {
        view: ViewId,
        part: HBar,
    },
    Status {
        view: ViewId,
    },
    /// A part of the breadcrumbs over the view; a `…` stands for the
    /// innermost part it hides.
    Breadcrumb {
        view: ViewId,
        part: BreadcrumbPart,
    },
    Tab {
        document: DocumentId,
    },
    /// The `…` at an edge of the tab bar with tabs hidden past it, and
    /// the first hidden tab there.
    TabEdge {
        side: Side,
        document: DocumentId,
    },
    Minibuffer,
    /// The picker's box, which takes the pointer from what is under it;
    /// `row` is the list row under the point, from the first shown.
    Picker {
        row: Option<usize>,
    },
    /// The explorer's box, as `Picker`.
    Explorer {
        row: Option<usize>,
    },
    /// The picker's or explorer's preview pane.
    PickerPreview,
    /// A popup's box, over the panes.
    Popup,
    /// A panel row of a dock, from the first shown.
    Panel {
        side: DockSide,
        row: usize,
    },
    /// A panel's tab in a dock's header.
    PanelTab {
        side: DockSide,
        panel: PanelId,
    },
    /// The band over a dock's separator a drag resizes it from.
    DockEdge {
        side: DockSide,
    },
    /// The dashboard over the panes; `row` is the row under the point,
    /// as an index into its rows.
    Dashboard {
        row: Option<usize>,
    },
    /// Nothing that takes the pointer: a separator, empty space, or a
    /// pane drawn before its text or top line changed.
    None,
}

/// Where on a scrollbar a press landed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bar {
    /// The thumb, `grab` pixels below its top.
    Thumb { grab: f32 },
    /// The free track: `top` puts the thumb's middle there, `grab` is
    /// half its height.
    Track { top: usize, grab: f32 },
}

/// Where on a horizontal scrollbar a press landed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HBar {
    /// The thumb, `grab` pixels right of its left edge.
    Thumb { grab: f32 },
    /// The free track: `left` puts the thumb's middle there, `grab` is
    /// half its width.
    Track { left: f32, grab: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Whether `rect` holds `point`, its right and bottom edges excluded.
pub(crate) fn contains(rect: Rect, (x, y): (f32, f32)) -> bool {
    rect.x <= x && x < rect.x + rect.width && rect.y <= y && y < rect.y + rect.height
}

/// `point` moved to the nearest place inside `rect`; `None` for an empty
/// rect.
pub(crate) fn clamp_into(rect: Rect, (x, y): (f32, f32)) -> Option<(f32, f32)> {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    let inside = |value: f32, start: f32, len: f32| value.clamp(start, start + len - 0.5);
    Some((
        inside(x, rect.x, rect.width),
        inside(y, rect.y, rect.height),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects_hold_their_top_left_edges_only() {
        let rect = Rect::new(10.0, 20.0, 30.0, 40.0);
        assert!(contains(rect, (10.0, 20.0)));
        assert!(contains(rect, (39.9, 59.9)));
        assert!(!contains(rect, (40.0, 30.0)));
        assert!(!contains(rect, (20.0, 60.0)));
        assert!(!contains(rect, (9.9, 30.0)));
        assert!(!contains(Rect::new(0.0, 0.0, 0.0, 10.0), (0.0, 5.0)));
    }

    #[test]
    fn points_clamp_into_a_rect() {
        let rect = Rect::new(10.0, 20.0, 30.0, 40.0);
        assert_eq!(clamp_into(rect, (0.0, 0.0)), Some((10.0, 20.0)));
        assert_eq!(clamp_into(rect, (100.0, 100.0)), Some((39.5, 59.5)));
        assert_eq!(clamp_into(rect, (15.0, 25.0)), Some((15.0, 25.0)));
        assert_eq!(clamp_into(Rect::new(0.0, 0.0, 0.0, 5.0), (1.0, 1.0)), None);
    }
}
