use std::ops::Range;

use glyph_editor::{Editor, ViewId, cursor_position};
use glyph_render::{ImageId, Layer, Rect, Scene, ShapeStats, TextSystem};

use crate::component::{Component, Frame, Options, Places, Size, Viewport};
use crate::hit::Hit;
use crate::lines::{Lines, Shaped};
use crate::theme::Theme;

/// What the window gives a frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameInput {
    /// The window in logical pixels.
    pub size: (f32, f32),
    pub cursor_visible: bool,
}

/// A stack of components; each frame every one gets its own layer, later
/// ones drawn over earlier ones.
#[derive(Debug, Default)]
pub struct Compositor {
    components: Vec<Box<dyn Component>>,
    theme: Theme,
    options: Options,
    logo: Option<ImageId>,
    lines: Lines,
    ranges: Vec<Range<usize>>,
    stats: ShapeStats,
    caret: Option<Rect>,
    /// The last frame's input and component areas, for hit tests.
    drawn: Option<(FrameInput, Vec<Rect>)>,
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
        let frame = frame_for(&self.theme, self.options, self.logo, text, input);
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
        let frame = frame_for(&self.theme, self.options, self.logo, text, input);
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
        let frame = frame_for(&self.theme, self.options, self.logo, text, input);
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

    /// Lays out, collects every component's lines, shapes them in one
    /// `TextSystem::shape_visible` call and renders one layer per
    /// component.
    pub fn frame(&mut self, editor: &Editor, text: &mut TextSystem, input: FrameInput) -> Scene {
        let frame = frame_for(&self.theme, self.options, self.logo, text, input);
        let areas = self.layout(editor, &frame);
        self.lines.clear();
        self.ranges.clear();
        for (component, &area) in self.components.iter().zip(&areas) {
            let start = self.lines.len();
            component.lines(editor, area, &frame, &mut self.lines);
            self.ranges.push(start..self.lines.len());
        }
        self.stats = text.shape_visible(self.lines.iter());
        let mut caret = None;
        let text = &*text;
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
        let frame = frame_for(&self.theme, self.options, self.logo, text, *input);
        self.components
            .iter()
            .zip(areas)
            .rev()
            .find_map(|(component, &area)| component.hit(editor, area, &frame, text, point))
            .unwrap_or(Hit::None)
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
    }
}

/// Fixed-height components dock at the bottom, the later in the stack
/// the lower, then `Top` ones at the top, the earlier the higher, in
/// what the bottom ones leave; `Fill` ones share what is left between,
/// and `Overlay` ones lie over that same area.
pub(crate) fn layout((width, height): (f32, f32), sizes: &[Size]) -> Vec<Rect> {
    let mut bottom = height.max(0.0);
    let mut areas = vec![Rect::default(); sizes.len()];
    for (area, size) in areas.iter_mut().zip(sizes).rev() {
        if let Size::Height(wanted) = *size {
            let taken = wanted.clamp(0.0, bottom);
            bottom -= taken;
            *area = Rect::new(0.0, bottom, width, taken);
        }
    }
    let mut top = 0.0;
    for (area, size) in areas.iter_mut().zip(sizes) {
        if let Size::Top(wanted) = *size {
            let taken = wanted.clamp(0.0, bottom - top);
            *area = Rect::new(0.0, top, width, taken);
            top += taken;
        }
    }
    for (area, size) in areas.iter_mut().zip(sizes) {
        if matches!(size, Size::Fill | Size::Overlay) {
            *area = Rect::new(0.0, top, width, bottom - top);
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
            &[Size::Fill, Size::Height(20.0), Size::Overlay],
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
                Size::Overlay,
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
