use std::ops::Range;

use querion_editor::{DockSide, Editor, FollowX, ViewId, cursor_position};
use querion_render::{ImageId, Layer, Rect, Scene, ShapeStats, TextSystem};

use crate::component::{Component, Frame, Options, Over, Places, Size, Viewport};
use crate::hit::Hit;
use crate::lines::{Lines, Shaped};
use crate::theme::Theme;

/// What the window gives a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameInput {
    /// The window in logical pixels.
    pub size: (f32, f32),
    pub cursor_visible: bool,
    /// The step of the spinners, below `SPINNER_STEPS`.
    pub spinner: usize,
    /// Physical pixels per logical pixel.
    pub scale: f32,
}

/// A stack of components; each frame every one gets its own layer, later
/// ones drawn over earlier ones.
#[derive(Debug, Default)]
pub struct Compositor {
    components: Vec<Box<dyn Component>>,
    theme: Theme,
    options: Options,
    logo: Option<ImageId>,
    logo_source: Option<(u32, u32)>,
    lines: Lines,
    ranges: Vec<Range<usize>>,
    stats: ShapeStats,
    caret: Option<Rect>,
    /// The last frame's input and component areas, for hit tests.
    drawn: Option<(FrameInput, Vec<Rect>)>,
    /// The input and areas `shape` laid out, until `render` draws them.
    shaped: Option<(FrameInput, Vec<Rect>)>,
}

impl Compositor {
    #[must_use]
    pub fn new(theme: Theme) -> Self {
        Self {
            theme,
            ..Self::default()
        }
    }

    pub fn push(&mut self, component: Box<dyn Component>) {
        self.components.push(component);
    }

    #[must_use]
    pub const fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Colors are read at draw time, so the next frame draws with it.
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }

    pub const fn set_options(&mut self, options: Options) {
        self.options = options;
    }

    #[must_use]
    pub const fn options(&self) -> Options {
        self.options
    }

    /// The image the dashboard draws as its logo; `None` keeps its space
    /// empty.
    pub const fn set_logo(&mut self, logo: Option<ImageId>) {
        self.logo = logo;
    }

    #[must_use]
    pub const fn logo(&self) -> Option<ImageId> {
        self.logo
    }

    /// The logo art's size in pixels, which the dashboard keeps the
    /// aspect of; `None` lays it out square.
    pub const fn set_logo_source(&mut self, size: Option<(u32, u32)>) {
        self.logo_source = size;
    }

    /// The physical pixels the dashboard's logo covers in this layout,
    /// the size a copy drawn 1:1 has; `None` when it is not shown.
    #[must_use]
    pub fn logo_size(
        &self,
        editor: &Editor,
        text: &TextSystem,
        input: FrameInput,
    ) -> Option<(u32, u32)> {
        let frame = frame_for(
            &self.theme,
            self.options,
            self.logo,
            self.logo_source,
            text,
            input,
        );
        self.components
            .iter()
            .zip(self.layout(editor, &frame))
            .find_map(|(component, area)| component.logo_size(editor, area, &frame))
    }

    /// What the last `frame` shaped.
    #[must_use]
    pub const fn stats(&self) -> ShapeStats {
        self.stats
    }

    /// The primary cursor's rectangle in the last `frame`, in logical
    /// pixels; `None` when no component showed it.
    #[must_use]
    pub const fn caret(&self) -> Option<Rect> {
        self.caret
    }

    /// Every view the components show with the lines and cells that fit
    /// it in this layout.
    #[must_use]
    pub fn viewports(
        &self,
        editor: &Editor,
        text: &TextSystem,
        input: FrameInput,
    ) -> Vec<Viewport> {
        let frame = frame_for(
            &self.theme,
            self.options,
            self.logo,
            self.logo_source,
            text,
            input,
        );
        let mut out = Vec::new();
        for (component, area) in self.components.iter().zip(self.layout(editor, &frame)) {
            component.viewports(editor, area, &frame, &mut out);
        }
        out
    }

    /// How many rows the picker shows in this layout and the preview
    /// pane's rows when it has room, if a component draws it.
    #[must_use]
    pub fn picker_rows(
        &self,
        editor: &Editor,
        text: &TextSystem,
        input: FrameInput,
    ) -> Option<(usize, Option<usize>)> {
        let frame = frame_for(
            &self.theme,
            self.options,
            self.logo,
            self.logo_source,
            text,
            input,
        );
        self.components
            .iter()
            .zip(self.layout(editor, &frame))
            .find_map(|(component, area)| component.picker_rows(area, &frame))
    }

    /// The columns and rows a popup may take in this layout, if a
    /// component draws the popups.
    #[must_use]
    pub fn popup_size(
        &self,
        editor: &Editor,
        text: &TextSystem,
        input: FrameInput,
    ) -> Option<(usize, usize)> {
        let frame = frame_for(
            &self.theme,
            self.options,
            self.logo,
            self.logo_source,
            text,
            input,
        );
        self.components
            .iter()
            .zip(self.layout(editor, &frame))
            .find_map(|(component, area)| component.popup_size(area, &frame))
    }

    /// Where the components before `upto` drew the popups' anchors.
    fn places(&self, editor: &Editor, text: &TextSystem, upto: usize) -> Places {
        let popups = editor.popups();
        if !popups.is_open() {
            return Places::default();
        }
        let view = editor.focused();
        let ask = |pos: usize| {
            self.components[..upto]
                .iter()
                .find_map(|component| component.place(editor, text, view, pos))
        };
        let cursor = editor.view(view).ok().and_then(|v| {
            let doc = editor.document(v.document()).ok()?;
            Some(cursor_position(
                doc.text().slice(..),
                v.selection().primary(),
            ))
        });
        Places {
            hover: popups
                .hover()
                .filter(|hover| hover.view() == view)
                .and_then(|hover| ask(hover.anchor())),
            menu: popups
                .menu()
                .filter(|menu| menu.view() == view)
                .and_then(|menu| ask(menu.anchor())),
            cursor: popups
                .signature()
                .filter(|signature| signature.view() == view)
                .and(cursor)
                .and_then(ask),
        }
    }

    /// `shape`, then `render`: a frame without the views following
    /// their cursors sideways.
    pub fn frame(&mut self, editor: &Editor, text: &mut TextSystem, input: FrameInput) -> Scene {
        self.shape(editor, text, input);
        self.render(editor, text)
    }

    /// Lays out, collects every component's lines and shapes them in one
    /// `TextSystem::shape_visible` call, for `follows` and `render`.
    pub fn shape(&mut self, editor: &Editor, text: &mut TextSystem, input: FrameInput) {
        let frame = frame_for(
            &self.theme,
            self.options,
            self.logo,
            self.logo_source,
            text,
            input,
        );
        let areas = self.layout(editor, &frame);
        self.lines.clear();
        self.ranges.clear();
        for (component, &area) in self.components.iter().zip(&areas) {
            let start = self.lines.len();
            component.lines(editor, area, &frame, &mut self.lines);
            self.ranges.push(start..self.lines.len());
        }
        self.stats = text.shape_visible(self.lines.iter());
        self.shaped = Some((input, areas));
    }

    /// What the frame `shape` made draws of each view, for
    /// `Editor::follow_x` before `render`; `text` must still hold its
    /// shaped lines.
    #[must_use]
    pub fn follows(&self, editor: &Editor, text: &TextSystem) -> Vec<(ViewId, FollowX)> {
        let Some((input, areas)) = &self.shaped else {
            return Vec::new();
        };
        let frame = frame_for(
            &self.theme,
            self.options,
            self.logo,
            self.logo_source,
            text,
            *input,
        );
        let mut out = Vec::new();
        for ((component, &area), range) in self.components.iter().zip(areas).zip(&self.ranges) {
            let shaped = Shaped::new(text, range.clone());
            component.follows(editor, area, &frame, &shaped, &mut out);
        }
        out
    }

    /// Renders one layer per component from the lines the last `shape`
    /// shaped; an empty scene without one.
    pub fn render(&mut self, editor: &Editor, text: &TextSystem) -> Scene {
        let Some((input, areas)) = self.shaped.take() else {
            return Scene {
                background: self.theme.background,
                layers: Vec::new(),
            };
        };
        let frame = frame_for(
            &self.theme,
            self.options,
            self.logo,
            self.logo_source,
            text,
            input,
        );
        let mut caret = None;
        let layers = self
            .components
            .iter()
            .zip(&areas)
            .zip(&self.ranges)
            .enumerate()
            .map(|(n, ((component, &area), range))| {
                let mut layer = Layer::default();
                let shaped = Shaped::new(text, range.clone());
                let frame = Frame {
                    places: self.places(editor, text, n),
                    ..frame
                };
                component.render(editor, area, &frame, &shaped, &mut layer);
                if caret.is_none() {
                    caret = component.caret(editor, area, &frame, &shaped);
                }
                layer
            })
            .collect();
        self.caret = caret;
        self.drawn = Some((input, areas));
        Scene {
            background: self.theme.background,
            layers,
        }
    }

    /// What lies under `point`, in logical pixels, in the last `frame`,
    /// asking the top component first; `text` must still hold that
    /// frame's shaped lines. `Hit::None` before any frame.
    #[must_use]
    pub fn hit(&self, editor: &Editor, text: &TextSystem, point: (f32, f32)) -> Hit {
        let Some((input, areas)) = &self.drawn else {
            return Hit::None;
        };
        let frame = frame_for(
            &self.theme,
            self.options,
            self.logo,
            self.logo_source,
            text,
            *input,
        );
        self.components
            .iter()
            .zip(areas)
            .rev()
            .find_map(|(component, &area)| component.hit(editor, area, &frame, text, point))
            .unwrap_or(Hit::None)
    }

    /// The pointer is over `hit`, `Hit::None` once it left the window;
    /// true when the next frame draws something else for it.
    #[must_use]
    pub fn hover(&self, hit: Hit) -> bool {
        self.components
            .iter()
            .fold(false, |changed, component| component.hover(hit) | changed)
    }

    /// The char offset in `view`'s text nearest `point` moved inside its
    /// text area, as the last frame drew it; `None` when that frame no
    /// longer matches the view's text or top line.
    #[must_use]
    pub fn text_at(
        &self,
        editor: &Editor,
        text: &TextSystem,
        view: ViewId,
        point: (f32, f32),
    ) -> Option<usize> {
        self.components
            .iter()
            .find_map(|component| component.text_at(editor, text, view, point))
    }

    /// `view`'s text area in the last frame.
    #[must_use]
    pub fn text_area(&self, view: ViewId) -> Option<Rect> {
        self.components
            .iter()
            .find_map(|component| component.text_area(view))
    }

    /// The top line that puts the top of `view`'s scrollbar thumb at
    /// `y - grab` in the last frame.
    #[must_use]
    pub fn scrollbar_top(&self, view: ViewId, y: f32, grab: f32) -> Option<usize> {
        self.components
            .iter()
            .find_map(|component| component.scrollbar_top(view, y, grab))
    }

    /// The `left` that puts the left of `view`'s horizontal scrollbar
    /// thumb at `x - grab` in the last frame.
    #[must_use]
    pub fn scrollbar_left(&self, view: ViewId, x: f32, grab: f32) -> Option<f32> {
        self.components
            .iter()
            .find_map(|component| component.scrollbar_left(view, x, grab))
    }

    /// Each dock's list rows and columns in this layout, 0 rows for one
    /// not drawn, for `Editor::set_dock_size`.
    #[must_use]
    pub fn dock_sizes(
        &self,
        editor: &Editor,
        text: &TextSystem,
        input: FrameInput,
    ) -> Vec<(DockSide, usize, usize)> {
        let frame = frame_for(
            &self.theme,
            self.options,
            self.logo,
            self.logo_source,
            text,
            input,
        );
        self.components
            .iter()
            .zip(self.layout(editor, &frame))
            .filter_map(|(component, area)| component.dock_size(editor, area, &frame))
            .collect()
    }

    /// The size in cells a drag of `side`'s edge to `point` asks for, as
    /// the last frame drew the dock.
    #[must_use]
    pub fn dock_cells_at(
        &self,
        text: &TextSystem,
        side: DockSide,
        point: (f32, f32),
    ) -> Option<u16> {
        let (input, areas) = self.drawn.as_ref()?;
        let frame = frame_for(
            &self.theme,
            self.options,
            self.logo,
            self.logo_source,
            text,
            *input,
        );
        self.components
            .iter()
            .zip(areas)
            .find_map(|(component, &area)| component.dock_cells(side, area, &frame, point))
    }

    fn layout(&self, editor: &Editor, frame: &Frame<'_>) -> Vec<Rect> {
        let sizes: Vec<Size> = self
            .components
            .iter()
            .map(|c| c.size(editor, frame))
            .collect();
        layout(frame.size, &sizes)
    }
}

fn frame_for<'a>(
    theme: &'a Theme,
    options: Options,
    logo: Option<ImageId>,
    logo_source: Option<(u32, u32)>,
    text: &TextSystem,
    input: FrameInput,
) -> Frame<'a> {
    Frame {
        size: input.size,
        line_height: text.settings().line_height,
        cell_width: text.cell_width(),
        cursor_visible: input.cursor_visible,
        theme,
        options,
        places: Places::default(),
        logo,
        logo_source,
        spinner: input.spinner,
        scale: input.scale,
    }
}

/// Fixed-height components dock at the bottom over the whole width, the
/// later in the stack the lower. `Side` columns take the height left at
/// the left and right edges, the earlier the further out. In the middle
/// column between them `Top` ones dock at the top, the earlier the
/// higher, and `Inner` ones at the bottom, the later the lower; `Fill`
/// ones and `Overlay(Panes)` share what is left, `Overlay(Workspace)`
/// lies over everything above the fixed-height ones.
pub(crate) fn layout((width, height): (f32, f32), sizes: &[Size]) -> Vec<Rect> {
    let width = width.max(0.0);
    let mut bottom = height.max(0.0);
    let mut areas = vec![Rect::default(); sizes.len()];
    for (area, size) in areas.iter_mut().zip(sizes).rev() {
        if let Size::Height(wanted) = *size {
            let taken = wanted.clamp(0.0, bottom);
            bottom -= taken;
            *area = Rect::new(0.0, bottom, width, taken);
        }
    }
    let workspace = Rect::new(0.0, 0.0, width, bottom);
    let (mut left, mut right) = (0.0, width);
    for (area, size) in areas.iter_mut().zip(sizes) {
        if let Size::Side(side, wanted) = *size {
            let taken = wanted.clamp(0.0, right - left);
            if side == DockSide::Right {
                right -= taken;
                *area = Rect::new(right, 0.0, taken, bottom);
            } else {
                *area = Rect::new(left, 0.0, taken, bottom);
                left += taken;
            }
        }
    }
    let middle = right - left;
    let mut top = 0.0;
    for (area, size) in areas.iter_mut().zip(sizes) {
        if let Size::Top(wanted) = *size {
            let taken = wanted.clamp(0.0, bottom - top);
            *area = Rect::new(left, top, middle, taken);
            top += taken;
        }
    }
    for (area, size) in areas.iter_mut().zip(sizes).rev() {
        if let Size::Inner(wanted) = *size {
            let taken = wanted.clamp(0.0, bottom - top);
            bottom -= taken;
            *area = Rect::new(left, bottom, middle, taken);
        }
    }
    for (area, size) in areas.iter_mut().zip(sizes) {
        match size {
            Size::Fill | Size::Overlay(Over::Panes) => {
                *area = Rect::new(left, top, middle, bottom - top);
            }
            Size::Overlay(Over::Workspace) => *area = workspace,
            Size::Height(_) | Size::Top(_) | Size::Side(..) | Size::Inner(_) => {}
        }
    }
    areas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_heights_dock_at_the_bottom() {
        let areas = layout(
            (300.0, 200.0),
            &[Size::Fill, Size::Height(20.0), Size::Height(24.0)],
        );
        assert_eq!(
            areas,
            [
                Rect::new(0.0, 0.0, 300.0, 156.0),
                Rect::new(0.0, 156.0, 300.0, 20.0),
                Rect::new(0.0, 176.0, 300.0, 24.0),
            ]
        );
    }

    #[test]
    fn overlays_lie_over_the_fill_and_take_nothing() {
        let areas = layout(
            (300.0, 200.0),
            &[Size::Fill, Size::Height(20.0), Size::Overlay(Over::Panes)],
        );
        assert_eq!(
            areas,
            [
                Rect::new(0.0, 0.0, 300.0, 180.0),
                Rect::new(0.0, 180.0, 300.0, 20.0),
                Rect::new(0.0, 0.0, 300.0, 180.0),
            ]
        );
    }

    #[test]
    fn top_bars_dock_above_the_fill_and_the_overlay() {
        let areas = layout(
            (300.0, 200.0),
            &[
                Size::Top(24.0),
                Size::Fill,
                Size::Top(0.0),
                Size::Height(20.0),
                Size::Overlay(Over::Panes),
            ],
        );
        assert_eq!(
            areas,
            [
                Rect::new(0.0, 0.0, 300.0, 24.0),
                Rect::new(0.0, 24.0, 300.0, 156.0),
                Rect::new(0.0, 24.0, 300.0, 0.0),
                Rect::new(0.0, 180.0, 300.0, 20.0),
                Rect::new(0.0, 24.0, 300.0, 156.0),
            ]
        );
        let short = layout(
            (300.0, 30.0),
            &[Size::Top(24.0), Size::Fill, Size::Height(20.0)],
        );
        assert_eq!(
            short,
            [
                Rect::new(0.0, 0.0, 300.0, 10.0),
                Rect::new(0.0, 10.0, 300.0, 0.0),
                Rect::new(0.0, 10.0, 300.0, 20.0),
            ]
        );
    }

    #[test]
    fn side_docks_take_the_full_height_and_the_middle_holds_the_rest() {
        let areas = layout(
            (300.0, 200.0),
            &[
                Size::Top(20.0),
                Size::Fill,
                Size::Side(DockSide::Left, 50.0),
                Size::Side(DockSide::Right, 40.0),
                Size::Inner(30.0),
                Size::Overlay(Over::Panes),
                Size::Height(20.0),
                Size::Overlay(Over::Workspace),
            ],
        );
        assert_eq!(
            areas,
            [
                Rect::new(50.0, 0.0, 210.0, 20.0),
                Rect::new(50.0, 20.0, 210.0, 130.0),
                Rect::new(0.0, 0.0, 50.0, 180.0),
                Rect::new(260.0, 0.0, 40.0, 180.0),
                Rect::new(50.0, 150.0, 210.0, 30.0),
                Rect::new(50.0, 20.0, 210.0, 130.0),
                Rect::new(0.0, 180.0, 300.0, 20.0),
                Rect::new(0.0, 0.0, 300.0, 180.0),
            ]
        );
        let narrow = layout(
            (60.0, 100.0),
            &[
                Size::Side(DockSide::Left, 50.0),
                Size::Side(DockSide::Right, 40.0),
                Size::Fill,
            ],
        );
        assert_eq!(
            narrow,
            [
                Rect::new(0.0, 0.0, 50.0, 100.0),
                Rect::new(50.0, 0.0, 10.0, 100.0),
                Rect::new(50.0, 0.0, 0.0, 100.0),
            ]
        );
    }

    #[test]
    fn a_short_window_starves_the_fill() {
        let areas = layout((100.0, 10.0), &[Size::Fill, Size::Height(24.0)]);
        assert_eq!(
            areas,
            [
                Rect::new(0.0, 0.0, 100.0, 0.0),
                Rect::new(0.0, 0.0, 100.0, 10.0)
            ]
        );
        let none = layout((100.0, -5.0), &[Size::Fill, Size::Height(24.0)]);
        assert_eq!(none[1], Rect::new(0.0, 0.0, 100.0, 0.0));
    }
}
