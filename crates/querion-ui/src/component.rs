use std::fmt;

use querion_editor::{DockSide, Editor, FollowX, ViewId};
use querion_render::{ImageId, Layer, Quad, Rect, Rgba, TextSystem};

use crate::hit::Hit;
use crate::lines::{Lines, Shaped};
use crate::theme::Theme;

/// What the gutter numbers each line with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineNumbers {
    #[default]
    Absolute,
    /// The distance to the primary cursor's line, absolute in insert mode.
    Relative,
    Off,
}

/// When the tab bar is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabBarMode {
    /// With two or more tabs.
    #[default]
    Multiple,
    Always,
    Never,
}

/// What the header row over each pane's text shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BreadcrumbsMode {
    /// The directories, the file and the symbols.
    #[default]
    Full,
    /// The file and the symbols.
    File,
    /// The symbols alone.
    Symbols,
    /// No header row.
    Off,
}

/// The settings that change only how the window is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub line_numbers: LineNumbers,
    pub tab_bar: TabBarMode,
    pub breadcrumbs: BreadcrumbsMode,
    /// Whether the picker shows its keys in a row at the bottom.
    pub picker_hints: bool,
    /// Whether marks are Nerd Font icons rather than text.
    pub icons: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            line_numbers: LineNumbers::default(),
            tab_bar: TabBarMode::default(),
            breadcrumbs: BreadcrumbsMode::default(),
            picker_hints: true,
            icons: true,
        }
    }
}

/// Where the panes drew the popups' anchors in this frame, for the
/// components after them: the hover anchor, the start of the word being
/// completed, the primary cursor. `None` for an anchor out of view.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Places {
    pub hover: Option<Rect>,
    pub menu: Option<Rect>,
    pub cursor: Option<Rect>,
}

/// What every component sees of the frame being built.
#[derive(Debug, Clone, Copy)]
pub struct Frame<'a> {
    /// The window in logical pixels.
    pub size: (f32, f32),
    pub line_height: f32,
    pub cell_width: f32,
    pub cursor_visible: bool,
    pub theme: &'a Theme,
    pub options: Options,
    /// Empty until a component that draws the anchors rendered.
    pub places: Places,
    /// The dashboard's logo, once the renderer holds it.
    pub logo: Option<ImageId>,
    /// The logo's art in pixels, once decoded, for its aspect.
    pub logo_source: Option<(u32, u32)>,
    /// The step of the spinners, below `SPINNER_STEPS`.
    pub spinner: usize,
    /// Physical pixels per logical pixel.
    pub scale: f32,
}

/// A view's text area in whole lines and cells, for
/// `Editor::set_view_size`, and its width in logical pixels, for
/// `Editor::set_view_width`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    pub view: ViewId,
    pub rows: usize,
    pub columns: usize,
    pub width: f32,
}

/// How much of the window a component asks for, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Size {
    /// The space the others leave in the middle column.
    Fill,
    /// Docked at the bottom over the whole width with this height.
    Height(f32),
    /// Docked at the top of the middle column with this height.
    Top(f32),
    /// A column this wide at the left or right edge, over the height the
    /// `Height` ones leave.
    Side(DockSide, f32),
    /// Docked at the bottom of the middle column with this height.
    Inner(f32),
    /// Drawn over an area, taking none of it.
    Overlay(Over),
}

/// What an overlay lies over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Over {
    /// The area `Fill` components get.
    Panes,
    /// Everything above the `Height` components.
    Workspace,
}

/// One part of the window. It reads the editor and never changes it.
///
/// A frame asks every component for its `lines`, shapes them all in one
/// pass, then lets each `render` into its own layer with its lines shaped.
pub trait Component: fmt::Debug {
    fn size(&self, editor: &Editor, frame: &Frame<'_>) -> Size;

    /// Pushes the views this component shows in `area` with the lines
    /// and cells that fit them.
    fn viewports(
        &self,
        _editor: &Editor,
        _area: Rect,
        _frame: &Frame<'_>,
        _out: &mut Vec<Viewport>,
    ) {
    }

    /// How many picker rows fit `area` and the preview pane's rows when
    /// the box has room for it, for `Editor::set_picker_room`, if this
    /// component draws the picker.
    fn picker_rows(&self, _area: Rect, _frame: &Frame<'_>) -> Option<(usize, Option<usize>)> {
        None
    }

    /// The columns and rows a popup may take in `area`, for
    /// `Editor::set_popup_size`, if this component draws the popups.
    fn popup_size(&self, _area: Rect, _frame: &Frame<'_>) -> Option<(usize, usize)> {
        None
    }

    /// The physical pixels the dashboard's logo covers in `area`, if
    /// this component draws it there.
    fn logo_size(&self, _editor: &Editor, _area: Rect, _frame: &Frame<'_>) -> Option<(u32, u32)> {
        None
    }

    /// Where the char `pos` of `view`'s text was drawn in this frame,
    /// one cell wide and a line high; `None` when this component does
    /// not show it or it is out of view.
    fn place(
        &self,
        _editor: &Editor,
        _text: &TextSystem,
        _view: ViewId,
        _pos: usize,
    ) -> Option<Rect> {
        None
    }

    /// Pushes the text lines this component shows, in screen order.
    fn lines(&self, editor: &Editor, area: Rect, frame: &Frame<'_>, lines: &mut Lines);

    fn render(
        &self,
        editor: &Editor,
        area: Rect,
        frame: &Frame<'_>,
        shaped: &Shaped<'_>,
        layer: &mut Layer,
    );

    /// Where the focused view's primary cursor is drawn, if this
    /// component shows it, for the input method to place its popup.
    fn caret(
        &self,
        _editor: &Editor,
        _area: Rect,
        _frame: &Frame<'_>,
        _shaped: &Shaped<'_>,
    ) -> Option<Rect> {
        None
    }

    /// What lies under `point` as the last frame drew it in `area`;
    /// `None` lets the components below answer. `text` still holds that
    /// frame's shaped lines.
    fn hit(
        &self,
        _editor: &Editor,
        _area: Rect,
        _frame: &Frame<'_>,
        _text: &TextSystem,
        _point: (f32, f32),
    ) -> Option<Hit> {
        None
    }

    /// The pointer is over `hit`, `Hit::None` when it left the window;
    /// true when what this component draws changed.
    fn hover(&self, _hit: Hit) -> bool {
        false
    }

    /// The char offset in `view`'s text nearest `point` moved inside the
    /// view's text area as last drawn, for a drag that left it; `None`
    /// when this component does not show the view or drew it before its
    /// text or top line changed.
    fn text_at(
        &self,
        _editor: &Editor,
        _text: &TextSystem,
        _view: ViewId,
        _point: (f32, f32),
    ) -> Option<usize> {
        None
    }

    /// The view's text area as last drawn.
    fn text_area(&self, _view: ViewId) -> Option<Rect> {
        None
    }

    /// The list rows and columns of the dock this component draws in
    /// `area`, for `Editor::set_dock_size`; 0 rows when it is not drawn.
    fn dock_size(
        &self,
        _editor: &Editor,
        _area: Rect,
        _frame: &Frame<'_>,
    ) -> Option<(DockSide, usize, usize)> {
        None
    }

    /// The size in cells a drag of `side`'s edge to `point` asks for, if
    /// this component draws that dock in `area`.
    fn dock_cells(
        &self,
        _side: DockSide,
        _area: Rect,
        _frame: &Frame<'_>,
        _point: (f32, f32),
    ) -> Option<u16> {
        None
    }

    /// The top line that puts the top of `view`'s scrollbar thumb at
    /// `y - grab`, as last drawn.
    fn scrollbar_top(&self, _view: ViewId, _y: f32, _grab: f32) -> Option<usize> {
        None
    }

    /// The `left` that puts the left of `view`'s horizontal scrollbar
    /// thumb at `x - grab`, as last drawn.
    fn scrollbar_left(&self, _view: ViewId, _x: f32, _grab: f32) -> Option<f32> {
        None
    }

    /// Pushes what this component drew of each view it shows in `area`
    /// with its lines `shaped`, for `Editor::follow_x`.
    fn follows(
        &self,
        _editor: &Editor,
        _area: Rect,
        _frame: &Frame<'_>,
        _shaped: &Shaped<'_>,
        _out: &mut Vec<(ViewId, FollowX)>,
    ) {
    }
}

/// `rect` cut to `clip`; nothing when they do not overlap.
pub(crate) fn clipped(rect: Rect, clip: Rect) -> Option<Rect> {
    let left = rect.x.max(clip.x);
    let top = rect.y.max(clip.y);
    let right = (rect.x + rect.width).min(clip.x + clip.width);
    let bottom = (rect.y + rect.height).min(clip.y + clip.height);
    (right > left && bottom > top).then(|| Rect::new(left, top, right - left, bottom - top))
}

pub(crate) fn push_clipped(quads: &mut Vec<Quad>, rect: Rect, color: Rgba, clip: Rect) {
    if let Some(rect) = clipped(rect, clip) {
        quads.push(Quad::new(rect, color));
    }
}

pub(crate) fn is_empty(area: Rect) -> bool {
    area.width <= 0.0 || area.height <= 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgba = Rgba::rgb(255, 0, 0);

    #[test]
    fn quads_are_cut_to_the_clip() {
        let clip = Rect::new(10.0, 10.0, 100.0, 50.0);
        let mut quads = Vec::new();
        push_clipped(&mut quads, Rect::new(0.0, 20.0, 30.0, 10.0), RED, clip);
        push_clipped(&mut quads, Rect::new(100.0, 55.0, 30.0, 10.0), RED, clip);
        push_clipped(&mut quads, Rect::new(110.0, 20.0, 5.0, 5.0), RED, clip);
        push_clipped(&mut quads, Rect::new(20.0, 20.0, 5.0, 0.0), RED, clip);
        let rects: Vec<Rect> = quads.iter().map(|quad| quad.rect).collect();
        assert_eq!(
            rects,
            [
                Rect::new(10.0, 20.0, 20.0, 10.0),
                Rect::new(100.0, 55.0, 10.0, 5.0)
            ]
        );
    }
}
