use std::time::Instant;

use log::{debug, warn};
use querion_editor::{
    ClipText, DockSide, EditorError, Focus, Mode, PasteError, PromptKind, SelectionTarget, Unit,
    grapheme_column,
};
use querion_render::Rect;
use querion_ui::{Bar, FrameInput, HBar, Hit};
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta};
use winit::keyboard::ModifiersState;
use winit::window::CursorIcon;

use crate::activity::Guard;
use crate::clipboard::{ClipboardEvent, PASTE_TIMEOUT};
use crate::keys;
use crate::mouse::{self, Held, Pointer, Shape};

use super::App;
use querion_render::convert;

/// Whether the input method may take a prompt's text. A secret never
/// reaches it, since it sees and may store what is typed; one-key answers
/// would sit in its preedit.
pub(super) const fn ime_prompt(kind: &PromptKind) -> bool {
    match kind {
        PromptKind::Command
        | PromptKind::Search(_)
        | PromptKind::DatabaseFile
        | PromptKind::Statement(_)
        | PromptKind::Answer
        | PromptKind::ContainerUser
        | PromptKind::ExportPath
        | PromptKind::EnvFile
        | PromptKind::CellValue
        | PromptKind::FormField(_) => true,
        PromptKind::Quit { .. }
        | PromptKind::Recover
        | PromptKind::Secret
        | PromptKind::FormSecret(_)
        | PromptKind::KeepPassword
        | PromptKind::KeepFormPassword
        | PromptKind::ForgetPassword(_)
        | PromptKind::DiscardForm
        | PromptKind::RemoveConnection(_)
        | PromptKind::DatabaseQuestion
        | PromptKind::DatabaseRollback(_)
        | PromptKind::ExportReplace
        | PromptKind::DatabaseSubmit(_)
        | PromptKind::DropChanges(_) => false,
    }
}

/// The keyboard, pointer and input method state input is read with.
#[derive(Debug)]
pub(super) struct InputState {
    pub(super) modifiers: ModifiersState,
    pub(super) pointer: Pointer,
    /// Whether pointer buttons and the wheel do anything.
    pub(super) pointer_on: bool,
    pub(super) scroll_lines: u8,
    pub(super) ime: ImeState,
    pub(super) key_at: Option<Instant>,
}

/// The system paste input waits for.
#[derive(Debug, Default)]
pub(super) struct PasteWait {
    /// Its seq, and when it gives up.
    pub(super) deadline: Option<(u64, Instant)>,
    /// Shows while it waits.
    pub(super) guard: Option<Guard>,
}

/// What the window was last told about the input method.
#[derive(Debug, Default)]
pub(super) struct ImeState {
    pub(super) allowed: bool,
    pub(super) area: Option<Rect>,
}

impl App {
    pub(super) fn clipboard(&mut self, event: ClipboardEvent) {
        match event {
            ClipboardEvent::Pasted {
                seq,
                target,
                result,
            } => self.pasted(seq, target, result),
            ClipboardEvent::Lost(target) => {
                debug!("another app took the {target:?} selection");
                self.editor.set_selection_owned(target, false);
            }
            ClipboardEvent::Disconnected => self.editor.set_clipboard_available(false),
        }
    }

    /// A frame of the window as it is now, before anything is drawn.
    pub(super) fn frame_input(&self, cursor_visible: bool, spinner: usize) -> Option<FrameInput> {
        let running = self.running.as_ref()?;
        let size = running.surface.size();
        let scale = running.scale;
        let logical = (
            convert::f32_from_u32(size.0) / scale,
            convert::f32_from_u32(size.1) / scale,
        );
        Some(FrameInput {
            size: logical,
            cursor_visible,
            spinner,
            scale,
        })
    }

    /// Hands a system paste to the editor, which then runs the input held
    /// while it waited.
    pub(super) fn pasted(
        &mut self,
        seq: u64,
        target: SelectionTarget,
        result: Result<String, PasteError>,
    ) {
        if let Some((waited, _)) = self.paste.deadline
            && waited == seq
        {
            self.paste.deadline = None;
        }
        if result == Err(PasteError::Unavailable) {
            self.editor.set_clipboard_available(false);
        }
        let now = Instant::now();
        if let Err(error) = self.editor.paste_result(seq, target, result, now) {
            warn!("paste: {error}");
            self.editor.set_message(error.to_string());
        }
        self.after_input(now);
    }

    /// Gives up a paste past its deadline.
    pub(super) fn paste_timed_out(&mut self, now: Instant) {
        let Some((seq, at)) = self.paste.deadline else {
            return;
        };
        if now < at {
            return;
        }
        self.paste.deadline = None;
        if let Err(error) = self.editor.paste_timeout(seq) {
            warn!("paste: {error}");
            self.editor.set_message(error.to_string());
        }
        self.after_input(now);
    }

    pub(super) fn key(&mut self, event: &KeyEvent, now: Instant) {
        let Some(press) = keys::press(
            &event.logical_key,
            event.physical_key,
            event.text.as_deref(),
            self.input.modifiers,
        ) else {
            return;
        };
        if let Err(error) = self.editor.key(&press, now) {
            warn!("{}: {error}", press.key);
            self.editor.set_message(error.to_string());
        }
    }

    /// What the last frame has under the pointer.
    pub(super) fn hit(&self) -> Hit {
        match (&self.text, self.input.pointer.at) {
            (Some(text), Some(at)) => self.compositor.hit(&self.editor, text, at),
            _ => Hit::None,
        }
    }

    pub(super) fn report(&mut self, result: Result<bool, EditorError>) -> bool {
        result.unwrap_or_else(|error| {
            warn!("pointer: {error}");
            self.editor.set_message(error.to_string());
            true
        })
    }

    pub(super) fn set_shape(&mut self, shape: Shape) {
        if shape != self.input.pointer.shape
            && let Some(running) = &self.running
        {
            running.window.set_cursor(match shape {
                Shape::Arrow => CursorIcon::Default,
                Shape::Text => CursorIcon::Text,
                Shape::ColumnResize => CursorIcon::ColResize,
                Shape::RowResize => CursorIcon::RowResize,
            });
            self.input.pointer.shape = shape;
        }
    }

    pub(super) fn pointer_moved(&mut self, at: (f32, f32), now: Instant) {
        self.input.pointer.at = Some(at);
        let Some(held) = self.input.pointer.held else {
            let hit = self.hit();
            self.set_shape(match hit {
                Hit::Text { .. } => Shape::Text,
                Hit::DockEdge {
                    side: DockSide::Bottom,
                } => Shape::RowResize,
                Hit::DockEdge { .. } => Shape::ColumnResize,
                _ => Shape::Arrow,
            });
            if let Hit::Dashboard { row: Some(row) } = hit
                && self.editor.hover_dashboard(row)
            {
                self.redraw_soon();
            }
            return;
        };
        if self.drag(held, at) {
            self.after_input(now);
        }
        self.input.pointer.autoscroll = match held {
            Held::Text { view, .. }
                if self.past_text(view, at).is_some() || self.past_side(view, at).is_some() =>
            {
                self.input.pointer.autoscroll.or(Some(now))
            }
            Held::Text { .. } | Held::Thumb { .. } | Held::HThumb { .. } | Held::Edge { .. } => {
                None
            }
        };
    }

    /// The held drag follows the pointer at `at`.
    pub(super) fn drag(&mut self, held: Held, at: (f32, f32)) -> bool {
        let Some(text) = &self.text else {
            return false;
        };
        match held {
            Held::Text { view, .. } => {
                let Some(pos) = self.compositor.text_at(&self.editor, text, view, at) else {
                    return false;
                };
                if let Ok(v) = self.editor.view(view)
                    && let Ok(doc) = self.editor.document(v.document())
                {
                    let column = grapheme_column(doc.text().slice(..), pos);
                    self.input.pointer.held = Some(Held::Text { view, column });
                }
                let dragged = self.editor.drag(view, pos);
                self.report(dragged)
            }
            Held::Thumb { view, grab } => {
                let Some(top) = self.compositor.scrollbar_top(view, at.1, grab) else {
                    return false;
                };
                let scrolled = self.editor.scroll_view_to(view, top);
                self.report(scrolled)
            }
            Held::HThumb { view, grab } => {
                let Some(left) = self.compositor.scrollbar_left(view, at.0, grab) else {
                    return false;
                };
                let scrolled = self.editor.scroll_view_x_to(view, left);
                self.report(scrolled)
            }
            Held::Edge { side } => self
                .compositor
                .dock_cells_at(text, side, at)
                .is_some_and(|cells| self.editor.resize_dock(side, cells)),
        }
    }

    /// The start of `line` in the view's text, its end past the last line.
    pub(super) fn line_start(&self, view: querion_editor::ViewId, line: usize) -> Option<usize> {
        let v = self.editor.view(view).ok()?;
        let text = self.editor.document(v.document()).ok()?.text();
        Some(if line < text.len_lines() {
            text.line_to_char(line)
        } else {
            text.len_chars()
        })
    }

    /// How far above (negative) or below the view's text the pointer is.
    pub(super) fn past_text(
        &self,
        view: querion_editor::ViewId,
        (_, y): (f32, f32),
    ) -> Option<f32> {
        let area = self.compositor.text_area(view)?;
        if y < area.y {
            Some(y - area.y)
        } else if y >= area.y + area.height {
            Some(y - (area.y + area.height) + 1.0)
        } else {
            None
        }
    }

    /// How far left (negative) or right of the view's text the pointer
    /// is.
    pub(super) fn past_side(
        &self,
        view: querion_editor::ViewId,
        (x, _): (f32, f32),
    ) -> Option<f32> {
        let area = self.compositor.text_area(view)?;
        if x < area.x {
            Some(x - area.x)
        } else if x >= area.x + area.width {
            Some(x - (area.x + area.width) + 1.0)
        } else {
            None
        }
    }

    /// One autoscroll step when it is due: lines past the top or bottom,
    /// cells past the left or right edge.
    pub(super) fn autoscroll(&mut self, now: Instant) {
        let (Some(due), Some(Held::Text { view, column }), Some(at)) = (
            self.input.pointer.autoscroll,
            self.input.pointer.held,
            self.input.pointer.at,
        ) else {
            self.input.pointer.autoscroll = None;
            return;
        };
        if now < due {
            return;
        }
        let (past, side) = (self.past_text(view, at), self.past_side(view, at));
        if past.is_none() && side.is_none() {
            self.input.pointer.autoscroll = None;
            return;
        }
        let (line_height, cell) = self.text.as_ref().map_or((0.0, 0.0), |text| {
            (text.settings().line_height, text.cell_width())
        });
        let mut changed = false;
        if let Some(side) = side {
            let cells = convert::f32_from_usize(mouse::autoscroll_lines(side.abs(), cell));
            let dx = cells * cell * side.signum();
            let scrolled = self.editor.scroll_view_x(view, dx);
            changed |= self.report(scrolled);
        }
        if let Some(past) = past {
            let lines = mouse::autoscroll_lines(past.abs(), line_height);
            let lines = if past < 0.0 {
                -(isize::try_from(lines).unwrap_or(isize::MAX))
            } else {
                isize::try_from(lines).unwrap_or(isize::MAX)
            };
            let dragged = self.editor.drag_lines(view, lines, column);
            changed |= self.report(dragged);
        } else if let Some(text) = &self.text
            && let Some(pos) = self.compositor.text_at(&self.editor, text, view, at)
        {
            let dragged = self.editor.drag(view, pos);
            changed |= self.report(dragged);
        }
        if changed {
            self.after_input(now);
        }
        self.input.pointer.autoscroll = Some(now + mouse::AUTOSCROLL_STEP);
    }

    pub(super) fn pointer_button(
        &mut self,
        button: MouseButton,
        state: ElementState,
        now: Instant,
    ) {
        if !self.input.pointer_on {
            return;
        }
        if state == ElementState::Released {
            if button == MouseButton::Left && self.input.pointer.held.take().is_some() {
                self.input.pointer.autoscroll = None;
                self.editor.release();
                self.after_input(now);
            }
            return;
        }
        let Some(at) = self.input.pointer.at else {
            return;
        };
        let count = self.input.pointer.clicks.press(now, at, button);
        let hit = self.hit();
        let closed = self.editor.popups().is_open();
        self.editor.close_popups();
        let changed = closed
            | match button {
                MouseButton::Left => self.left_press(hit, count, now),
                MouseButton::Middle => match hit {
                    Hit::Tab { document } => {
                        let closed = self.editor.close_tab(document);
                        self.report(closed)
                    }
                    _ => false,
                },
                _ => false,
            };
        if changed {
            self.after_input(now);
        }
    }

    pub(super) fn left_press(&mut self, hit: Hit, count: u32, now: Instant) -> bool {
        if self.editor.picker().is_some() {
            let result = match hit {
                Hit::Picker { row: Some(row) } => self.editor.click_picker(row, count, now),
                Hit::Picker { row: None } => Ok(false),
                _ => {
                    self.editor.close_picker();
                    Ok(true)
                }
            };
            return self.report(result);
        }
        let kind = mouse::click_kind(self.input.modifiers);
        let (result, held) = match hit {
            Hit::Text { view, pos } => (
                self.editor.click(view, pos, Unit::of_clicks(count), kind),
                Some(Held::Text { view, column: 0 }),
            ),
            Hit::Gutter { view, line } => (
                self.editor.click_line(view, line, kind),
                Some(Held::Text { view, column: 0 }),
            ),
            Hit::Virtual { view, line, .. } => (
                self.line_start(view, line).map_or(Ok(false), |pos| {
                    self.editor.click(view, pos, Unit::Grapheme, kind)
                }),
                Some(Held::Text { view, column: 0 }),
            ),
            Hit::Scrollbar { view, part } => {
                let (result, grab) = match part {
                    Bar::Thumb { grab } => (Ok(false), grab),
                    Bar::Track { top, grab } => (self.editor.scroll_view_to(view, top), grab),
                };
                (result, Some(Held::Thumb { view, grab }))
            }
            Hit::HScrollbar { view, part } => {
                let (result, grab) = match part {
                    HBar::Thumb { grab } => (Ok(false), grab),
                    HBar::Track { left, grab } => (self.editor.scroll_view_x_to(view, left), grab),
                };
                (result, Some(Held::HThumb { view, grab }))
            }
            Hit::Status { view } => (self.editor.click_status(view), None),
            Hit::Tab { document } | Hit::TabEdge { document, .. } => {
                (self.editor.click_tab(document), None)
            }
            Hit::Dashboard { row: Some(row) } => (self.editor.click_dashboard(row, now), None),
            Hit::Panel { side, row } => (self.editor.click_panel(side, row, count), None),
            Hit::PanelTab { panel, .. } => (Ok(self.editor.click_panel_tab(panel)), None),
            Hit::DockEdge { side } => (Ok(false), Some(Held::Edge { side })),
            Hit::Minibuffer
            | Hit::Picker { .. }
            | Hit::Popup
            | Hit::Dashboard { row: None }
            | Hit::None => (Ok(false), None),
        };
        let keep = match result {
            Ok(true) => true,
            Ok(false) => matches!(
                held,
                Some(Held::Thumb { .. } | Held::HThumb { .. } | Held::Edge { .. })
            ),
            Err(_) => false,
        };
        if keep {
            self.input.pointer.held = held;
        }
        self.report(result)
    }

    pub(super) fn pointer_wheel(&mut self, delta: MouseScrollDelta, now: Instant) {
        if !self.input.pointer_on {
            return;
        }
        match self.hit() {
            Hit::Popup => {
                self.popup_wheel(delta, now);
                return;
            }
            Hit::Picker { .. } => {
                self.picker_wheel(delta, now);
                return;
            }
            Hit::Panel { side, .. } | Hit::PanelTab { side, .. } => {
                self.panel_wheel(side, delta, now);
                return;
            }
            _ => {}
        }
        let (Hit::Text { view, .. }
        | Hit::Gutter { view, .. }
        | Hit::Virtual { view, .. }
        | Hit::Scrollbar { view, .. }
        | Hit::HScrollbar { view, .. }
        | Hit::Status { view }) = self.hit()
        else {
            return;
        };
        let (Some(text), Some(running)) = (&self.text, &self.running) else {
            return;
        };
        let line_height = text.settings().line_height;
        let cell = text.cell_width();
        let scale = running.scale;
        let editor = &self.editor;
        self.input
            .pointer
            .wheel
            .keep(|view| editor.view(view).is_ok());
        let shift = self.input.modifiers.shift_key();
        let dx = self.input.pointer.wheel.pixels(
            view,
            delta,
            shift,
            self.input.scroll_lines,
            cell,
            scale,
        );
        let notch = matches!(delta, MouseScrollDelta::LineDelta(..));
        let lines = if shift && notch {
            0
        } else {
            self.input
                .pointer
                .wheel
                .lines(view, delta, self.input.scroll_lines, line_height, scale)
        };
        let mut changed = false;
        if dx != 0.0 {
            let scrolled = self.editor.scroll_view_x(view, dx);
            changed |= self.report(scrolled);
        }
        if lines != 0 {
            let scrolled = self.editor.scroll_view(view, lines);
            changed |= self.report(scrolled);
        }
        if changed {
            self.after_input(now);
        }
    }

    /// The wheel over the picker scrolls its list, in steps of the
    /// focused view's wheel count.
    pub(super) fn picker_wheel(&mut self, delta: MouseScrollDelta, now: Instant) {
        let (Some(text), Some(running)) = (&self.text, &self.running) else {
            return;
        };
        let line_height = text.settings().line_height;
        let scale = running.scale;
        let view = self.editor.focused();
        let lines = self.input.pointer.wheel.lines(
            view,
            delta,
            self.input.scroll_lines,
            line_height,
            scale,
        );
        let scrolled = lines != 0 && self.editor.scroll_picker(lines);
        if scrolled {
            self.after_input(now);
        }
    }

    /// The wheel over a dock scrolls its rows, in steps of the focused
    /// view's wheel count.
    pub(super) fn panel_wheel(&mut self, side: DockSide, delta: MouseScrollDelta, now: Instant) {
        let (Some(text), Some(running)) = (&self.text, &self.running) else {
            return;
        };
        let line_height = text.settings().line_height;
        let scale = running.scale;
        let view = self.editor.focused();
        let lines = self.input.pointer.wheel.lines(
            view,
            delta,
            self.input.scroll_lines,
            line_height,
            scale,
        );
        if lines != 0 && self.editor.scroll_panel(side, lines) {
            self.after_input(now);
        }
    }

    /// The wheel over a popup scrolls it, in steps of the focused view's
    /// wheel count.
    pub(super) fn popup_wheel(&mut self, delta: MouseScrollDelta, now: Instant) {
        let (Some(text), Some(running)) = (&self.text, &self.running) else {
            return;
        };
        let line_height = text.settings().line_height;
        let scale = running.scale;
        let view = self.editor.focused();
        let lines = self.input.pointer.wheel.lines(
            view,
            delta,
            self.input.scroll_lines,
            line_height,
            scale,
        );
        if lines != 0 && self.editor.scroll_popup(lines) {
            self.after_input(now);
        }
    }

    pub(super) fn after_input(&mut self, now: Instant) {
        self.editor.settle_dashboard();
        self.requests();
        self.check_walk();
        self.recovery.files.sync(&self.editor, now, true);
        self.saver.input(now);
        self.input.key_at.get_or_insert(now);
        self.blink.on_input(now);
        let Some(running) = &self.running else {
            return;
        };
        let prompting = self
            .editor
            .prompt()
            .is_some_and(|prompt| ime_prompt(prompt.kind()));
        let panel_filtering = match self.editor.focused_on() {
            Focus::Panel(id) => self
                .editor
                .panel(id)
                .is_some_and(|panel| panel.list().is_filtering()),
            Focus::View(_) => false,
        };
        let allowed = self.editor.mode() == Mode::Insert
            || prompting
            || panel_filtering
            || self.editor.picker().is_some();
        if allowed != self.input.ime.allowed {
            running.window.set_ime_allowed(allowed);
            self.input.ime = ImeState {
                allowed,
                area: None,
            };
        }
        self.redraw_soon();
    }

    pub(super) fn set_selection(&mut self, target: SelectionTarget, text: ClipText) {
        match self.clipboard.set(target, text) {
            Ok(()) => self.editor.set_selection_owned(target, true),
            Err(error) => {
                debug!("{target:?} selection: {error}");
                self.editor.set_clipboard_available(false);
            }
        }
    }

    pub(super) fn paste(&mut self, target: SelectionTarget, seq: u64) {
        match self.clipboard.paste(target, seq) {
            Ok(()) => self.paste.deadline = Some((seq, Instant::now() + PASTE_TIMEOUT)),
            Err(error) => self.pasted(seq, target, Err(error)),
        }
    }
}
