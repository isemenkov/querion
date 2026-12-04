use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use querion_editor::{ClickKind, DockSide, ViewId};
use winit::dpi::PhysicalPosition;
use winit::event::{MouseButton, MouseScrollDelta};
use winit::keyboard::ModifiersState;

/// Presses closer together than this in time and space count as one
/// double or triple click; Wayland gives no system setting for it, this
/// is GTK's default.
const CLICK_TIME: Duration = Duration::from_millis(400);
/// Logical pixels a press may land from the last one and still count.
const CLICK_SLOP: f32 = 4.0;
/// Between two autoscroll steps of a drag held past the text.
pub(crate) const AUTOSCROLL_STEP: Duration = Duration::from_millis(50);
const AUTOSCROLL_MAX: usize = 8;

/// A window position in logical pixels.
#[allow(clippy::cast_possible_truncation)]
pub(crate) fn logical(position: PhysicalPosition<f64>, scale: f32) -> (f32, f32) {
    let scale = f64::from(scale.max(f32::EPSILON));
    ((position.x / scale) as f32, (position.y / scale) as f32)
}

/// The selection change a left click asks for with these modifiers.
pub(crate) fn click_kind(modifiers: ModifiersState) -> ClickKind {
    if modifiers.shift_key() {
        ClickKind::Extend
    } else if modifiers.alt_key() {
        ClickKind::Add
    } else {
        ClickKind::Replace
    }
}

/// Counts presses of one button close in time and place: 1, 2, 3, then
/// 1 again.
#[derive(Debug, Default)]
pub(crate) struct Clicks {
    last: Option<(Instant, (f32, f32), MouseButton, u32)>,
}

impl Clicks {
    pub(crate) fn press(&mut self, now: Instant, at: (f32, f32), button: MouseButton) -> u32 {
        let count = match self.last {
            Some((when, (x, y), last, count))
                if last == button
                    && now.saturating_duration_since(when) <= CLICK_TIME
                    && (at.0 - x).hypot(at.1 - y) <= CLICK_SLOP =>
            {
                count % 3 + 1
            }
            _ => 1,
        };
        self.last = Some((now, at, button, count));
        count
    }
}

/// Cells one wheel notch scrolls sideways per line a notch scrolls down.
const CELLS_PER_LINE: f32 = 2.0;

/// Wheel and touchpad travel turned into whole lines and whole logical
/// pixels sideways per view, the rest kept for the next event on that
/// view.
#[derive(Debug, Default)]
pub(crate) struct Wheel {
    rest: BTreeMap<ViewId, f32>,
    rest_x: BTreeMap<ViewId, f32>,
}

impl Wheel {
    /// The lines to scroll `view` down (up when negative): a notch is
    /// `scroll_lines` lines, touchpad pixels (physical, `scale` per
    /// logical pixel) one line per `line_height` logical pixels.
    /// Horizontal travel is ignored.
    #[allow(clippy::cast_possible_truncation)]
    pub(crate) fn lines(
        &mut self,
        view: ViewId,
        delta: MouseScrollDelta,
        scroll_lines: u8,
        line_height: f32,
        scale: f32,
    ) -> isize {
        let travel = match delta {
            MouseScrollDelta::LineDelta(_, y) => -y * f32::from(scroll_lines),
            MouseScrollDelta::PixelDelta(position) if line_height > 0.0 => {
                -(position.y as f32) / scale.max(f32::EPSILON) / line_height
            }
            MouseScrollDelta::PixelDelta(_) => 0.0,
        };
        let rest = self.rest.entry(view).or_default();
        let sum = *rest + travel;
        let whole = sum.trunc();
        *rest = sum - whole;
        whole as isize
    }

    /// The logical pixels to scroll `view` right (left when negative): a
    /// sideways notch, or a vertical one with `shift` held, is
    /// `scroll_lines` times two cells `cell` wide, touchpad pixels
    /// (physical, `scale` per logical pixel) their travel.
    #[allow(clippy::cast_possible_truncation)]
    pub(crate) fn pixels(
        &mut self,
        view: ViewId,
        delta: MouseScrollDelta,
        shift: bool,
        scroll_lines: u8,
        cell: f32,
        scale: f32,
    ) -> f32 {
        let travel = match delta {
            MouseScrollDelta::LineDelta(x, y) => {
                let notches = if shift { x + y } else { x };
                -notches * f32::from(scroll_lines) * CELLS_PER_LINE * cell
            }
            MouseScrollDelta::PixelDelta(position) => {
                -(position.x as f32) / scale.max(f32::EPSILON)
            }
        };
        let rest = self.rest_x.entry(view).or_default();
        let sum = *rest + travel;
        let whole = sum.trunc();
        *rest = sum - whole;
        whole
    }

    /// Drops what views no longer shown kept.
    pub(crate) fn keep(&mut self, shown: impl Fn(ViewId) -> bool) {
        self.rest.retain(|&view, _| shown(view));
        self.rest_x.retain(|&view, _| shown(view));
    }
}

/// Lines one autoscroll step moves a drag held `distance` logical pixels
/// past the text: one, and one more per line height further out, at most
/// `AUTOSCROLL_MAX`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
pub(crate) fn autoscroll_lines(distance: f32, line_height: f32) -> usize {
    if line_height <= 0.0 || distance <= 0.0 {
        return 1;
    }
    let extra = (distance / line_height).floor() as usize;
    (1 + extra).min(AUTOSCROLL_MAX)
}

/// What a held left button pressed on, which a drag keeps as its target
/// wherever the pointer goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Held {
    /// The text or the gutter of a view; `column` is the grapheme column
    /// the pointer was last over, for autoscroll.
    Text { view: ViewId, column: usize },
    /// A scrollbar thumb, grabbed `grab` pixels below its top.
    Thumb { view: ViewId, grab: f32 },
    /// A horizontal scrollbar thumb, grabbed `grab` pixels right of its
    /// left edge.
    HThumb { view: ViewId, grab: f32 },
    /// A dock's edge, resizing it.
    Edge { side: DockSide },
}

/// The pointer shape the window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Shape {
    #[default]
    Arrow,
    Text,
    ColumnResize,
    RowResize,
}

/// The pointer's place and the press being dragged.
#[derive(Debug, Default)]
pub(crate) struct Pointer {
    pub(crate) at: Option<(f32, f32)>,
    pub(crate) clicks: Clicks,
    pub(crate) held: Option<Held>,
    pub(crate) wheel: Wheel,
    /// When the next autoscroll step is due, while a drag is held past
    /// the text.
    pub(crate) autoscroll: Option<Instant>,
    pub(crate) shape: Shape,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_are_divided_by_the_scale() {
        let at = PhysicalPosition::new(300.0, 41.0);
        assert_eq!(logical(at, 1.0), (300.0, 41.0));
        assert_eq!(logical(at, 2.0), (150.0, 20.5));
        assert_eq!(logical(at, 1.5), (200.0, 41.0 / 1.5));
    }

    #[test]
    fn modifiers_pick_the_click_kind() {
        assert_eq!(click_kind(ModifiersState::empty()), ClickKind::Replace);
        assert_eq!(click_kind(ModifiersState::SHIFT), ClickKind::Extend);
        assert_eq!(click_kind(ModifiersState::ALT), ClickKind::Add);
        assert_eq!(
            click_kind(ModifiersState::ALT | ModifiersState::SHIFT),
            ClickKind::Extend
        );
    }

    #[test]
    fn clicks_count_to_three_and_start_over() {
        let mut clicks = Clicks::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let left = MouseButton::Left;
        let counts: Vec<u32> = [0, 100, 200, 300, 400]
            .into_iter()
            .map(|ms| clicks.press(at(ms), (10.0, 10.0), left))
            .collect();
        assert_eq!(counts, [1, 2, 3, 1, 2]);
        assert_eq!(clicks.press(at(801), (10.0, 10.0), left), 1);
        assert_eq!(clicks.press(at(900), (13.0, 12.0), left), 2);
        assert_eq!(clicks.press(at(1000), (13.0, 16.1), left), 1);
        assert_eq!(clicks.press(at(1100), (13.0, 16.1), MouseButton::Middle), 1);
        assert_eq!(clicks.press(at(1200), (13.0, 16.1), left), 1);
    }

    #[test]
    fn wheel_notches_and_touchpad_pixels_become_lines() {
        let mut wheel = Wheel::default();
        let view = querion_editor::Editor::new().focused();
        let notch = |y| MouseScrollDelta::LineDelta(0.0, y);
        let pixels = |y| MouseScrollDelta::PixelDelta(PhysicalPosition::new(30.0, y));
        assert_eq!(wheel.lines(view, notch(-1.0), 3, 20.0, 1.0), 3);
        assert_eq!(wheel.lines(view, notch(2.0), 3, 20.0, 1.0), -6);
        assert_eq!(wheel.lines(view, notch(-0.25), 1, 20.0, 1.0), 0);
        assert_eq!(wheel.lines(view, notch(-0.75), 1, 20.0, 1.0), 1);
        let mut touchpad = Wheel::default();
        assert_eq!(touchpad.lines(view, pixels(-15.0), 3, 20.0, 1.0), 0);
        assert_eq!(touchpad.lines(view, pixels(-15.0), 3, 20.0, 1.0), 1);
        let mut scaled = Wheel::default();
        assert_eq!(scaled.lines(view, pixels(-30.0), 3, 20.0, 2.0), 0);
        assert_eq!(scaled.lines(view, pixels(-20.0), 3, 20.0, 2.0), 1);
        assert_eq!(
            Wheel::default().lines(view, pixels(100.0), 3, 20.0, 1.0),
            -5
        );
        assert_eq!(Wheel::default().lines(view, pixels(100.0), 3, 0.0, 1.0), 0);
        wheel.keep(|_| false);
        assert!(wheel.rest.is_empty());
    }

    #[test]
    fn sideways_notches_shift_and_touchpad_pixels_scroll_sideways() {
        let view = querion_editor::Editor::new().focused();
        let notch = |x, y| MouseScrollDelta::LineDelta(x, y);
        let pixels = |x, y| MouseScrollDelta::PixelDelta(PhysicalPosition::new(x, y));
        let mut wheel = Wheel::default();
        assert_eq!(
            wheel.pixels(view, notch(-1.0, 0.0), false, 3, 10.0, 1.0),
            60.0
        );
        assert_eq!(
            wheel.pixels(view, notch(1.0, 0.0), false, 3, 10.0, 1.0),
            -60.0
        );
        assert_eq!(
            wheel.pixels(view, notch(0.0, -1.0), false, 3, 10.0, 1.0),
            0.0
        );
        assert_eq!(
            wheel.pixels(view, notch(0.0, -1.0), true, 3, 10.0, 1.0),
            60.0
        );
        assert_eq!(
            wheel.pixels(view, notch(0.0, 2.0), true, 1, 10.0, 1.0),
            -40.0
        );
        let mut touchpad = Wheel::default();
        assert_eq!(
            touchpad.pixels(view, pixels(-0.6, 9.0), false, 3, 10.0, 1.0),
            0.0
        );
        assert_eq!(
            touchpad.pixels(view, pixels(-0.6, 9.0), false, 3, 10.0, 1.0),
            1.0
        );
        assert_eq!(
            touchpad.pixels(view, pixels(-30.0, 0.0), true, 3, 10.0, 2.0),
            15.0
        );
        assert_eq!(wheel.lines(view, pixels(-30.0, 0.0), 3, 20.0, 1.0), 0);
        touchpad.keep(|_| false);
        assert!(touchpad.rest_x.is_empty());
    }

    #[test]
    fn autoscroll_speeds_up_further_out() {
        assert_eq!(autoscroll_lines(0.0, 20.0), 1);
        assert_eq!(autoscroll_lines(5.0, 20.0), 1);
        assert_eq!(autoscroll_lines(20.0, 20.0), 2);
        assert_eq!(autoscroll_lines(65.0, 20.0), 4);
        assert_eq!(autoscroll_lines(1000.0, 20.0), 8);
        assert_eq!(autoscroll_lines(50.0, 0.0), 1);
    }
}
